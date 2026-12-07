//! The overlay of a face's inset outline on its source triangulation.
//!
//! A bevelled face keeps what its source triangles still cover: the inset
//! outline is laid over them, and every cell of the overlay lies inside one
//! source triangle, whose corner values it interpolates. Interior vertices,
//! seams, slot boundaries and gradient changes therefore survive the bevel,
//! and the outline is split wherever a source edge crosses it, at points the
//! strips and neighbouring faces along it share.
//!
//! Everything is in the face's plane frame. Points closer than `eps` (the
//! packing precision of the output) are one point, and a point closer than
//! `eps` to a segment lies on it.
use anyhow::{Result, bail};
use glam::DVec2;
use vork_limits::host::{Array, Budget, Error};

/// A vertex of an outline ring: where it is, and the source vertex it is
/// when the outline did not move there.
#[derive(Clone, Copy, Debug)]
pub(super) struct RingVertex {
    pub at: DVec2,
    pub source: Option<usize>,
}

/// Where a split of an outline edge lies: a source vertex on the edge, or a
/// new point where a source edge crosses it, at parameter `t` from the
/// edge's start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Split {
    Source(usize),
    Crossing,
}

/// A vertex of a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Vertex {
    Source(usize),
    /// Ring `.0`, vertex `.1`.
    Ring(usize, usize),
}

/// A cell: its outline and holes, counterclockwise and clockwise, and the
/// patch it lies in.
#[derive(Debug)]
pub(super) struct Cell<'a> {
    pub rings: Array<'a, Array<'a, Vertex>>,
    pub patch: usize,
}

/// A uniform grid of segments over the face, for neighbourhood queries
/// whose cost follows what is near, not the size of the face.
#[derive(Clone, Copy)]
struct GridShape {
    origin: DVec2,
    size: f64,
    columns: usize,
    rows: usize,
}

struct Grid<'a> {
    shape: GridShape,
    offsets: Array<'a, usize>,
    segments: Array<'a, usize>,
    stamp: Array<'a, usize>,
    found: Array<'a, usize>,
    epoch: usize,
}

impl GridShape {
    fn new(points: impl Iterator<Item = DVec2>, segments: usize, eps: f64) -> Self {
        let (lo, hi) = points.fold(
            (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
            |(lo, hi), p| (lo.min(p), hi.max(p)),
        );
        let lo = lo - DVec2::splat(2. * eps);
        let span = (hi - lo + DVec2::splat(2. * eps)).max(DVec2::splat(eps.max(f64::MIN_POSITIVE)));
        let cells = (segments.max(1) as f64 * 2.).min(1e7);
        let size = ((span.x * span.y) / cells)
            .sqrt()
            .max(span.max_element() / 4096.)
            .max(eps);
        let columns = (span.x / size).ceil().max(1.) as usize;
        let rows = (span.y / size).ceil().max(1.) as usize;
        Self {
            origin: lo,
            size,
            columns,
            rows,
        }
    }

    fn column(&self, x: f64) -> usize {
        (((x - self.origin.x) / self.size).floor().max(0.) as usize).min(self.columns - 1)
    }

    fn row(&self, y: f64) -> usize {
        (((y - self.origin.y) / self.size).floor().max(0.) as usize).min(self.rows - 1)
    }

    /// The cells a segment, widened by `pad`, passes through.
    fn cover(&self, a: DVec2, b: DVec2, pad: f64, mut each: impl FnMut(usize)) {
        let (x0, x1) = (a.x.min(b.x) - pad, a.x.max(b.x) + pad);
        for c in self.column(x0)..=self.column(x1) {
            let cx0 = (self.origin.x + c as f64 * self.size).max(x0);
            let cx1 = (self.origin.x + (c + 1) as f64 * self.size).min(x1);
            let at = |x: f64| {
                if (b.x - a.x).abs() <= f64::MIN_POSITIVE {
                    (a.y.min(b.y), a.y.max(b.y))
                } else {
                    let t = ((x - a.x) / (b.x - a.x)).clamp(0., 1.);
                    let y = a.y + t * (b.y - a.y);
                    (y, y)
                }
            };
            let (l0, h0) = at(cx0);
            let (l1, h1) = at(cx1);
            let (y0, y1) = (l0.min(l1) - pad, h0.max(h1) + pad);
            for r in self.row(y0)..=self.row(y1) {
                each(r * self.columns + c);
            }
        }
    }
}

impl<'a> Grid<'a> {
    fn new(
        points: impl Iterator<Item = DVec2>,
        segments: usize,
        eps: f64,
        endpoints: impl Fn(usize) -> (DVec2, DVec2),
        budget: &'a Budget,
    ) -> Result<Self> {
        let shape = GridShape::new(points, segments, eps);
        let slots = shape
            .columns
            .checked_mul(shape.rows)
            .and_then(|n| n.checked_add(1))
            .ok_or(Error::Layout)?;
        let mut offsets = budget.array("bevel overlay grid offsets", slots, |_| 0usize)?;
        for id in 0..segments {
            let (a, b) = endpoints(id);
            shape.cover(a, b, eps, |c| offsets[c] += 1);
        }
        let mut total = 0usize;
        for n in &mut offsets[..] {
            total = total.checked_add(*n).ok_or(Error::Layout)?;
            *n = total;
        }
        let mut entries = budget.array("bevel overlay grid segments", total, |_| 0)?;
        // Fill backwards so each cell still visits edges in insertion order.
        for id in (0..segments).rev() {
            let (a, b) = endpoints(id);
            shape.cover(a, b, eps, |c| {
                offsets[c] -= 1;
                entries[offsets[c]] = id;
            });
        }
        Ok(Self {
            shape,
            offsets,
            segments: entries,
            stamp: budget.array("bevel overlay grid stamps", segments, |_| 0)?,
            found: budget.buffer("bevel overlay grid query", segments)?,
            epoch: 0,
        })
    }

    fn near(&mut self, a: DVec2, b: DVec2, pad: f64) -> &[usize] {
        self.epoch += 1;
        self.found.clear();
        self.shape.cover(a, b, pad, |c| {
            for &segment in &self.segments[self.offsets[c]..self.offsets[c + 1]] {
                if self.stamp[segment] != self.epoch {
                    self.stamp[segment] = self.epoch;
                    self.found.push(segment);
                }
            }
        });
        #[cfg(test)]
        work::PROBES.with(|c| c.set(c.get() + self.found.len() as u64));
        &self.found
    }
}

/// Work counters for tests: segments examined near a query, and splits
/// found.
#[cfg(test)]
pub(in crate::modelling) mod work {
    use std::cell::Cell;
    thread_local! {
        pub(in crate::modelling) static PROBES: Cell<u64> = const { Cell::new(0) };
        pub(in crate::modelling) static SPLITS: Cell<u64> = const { Cell::new(0) };
    }
    /// Run `f`; the probes and splits it made.
    pub(in crate::modelling) fn count<T>(f: impl FnOnce() -> T) -> (T, u64, u64) {
        PROBES.with(|c| c.set(0));
        SPLITS.with(|c| c.set(0));
        let value = f();
        (value, PROBES.with(Cell::get), SPLITS.with(Cell::get))
    }
}

fn cross(a: DVec2, b: DVec2) -> f64 {
    a.perp_dot(b)
}

/// Where `p` projects on the segment `a b`, as a parameter, and how far it
/// is from the segment's line.
fn project(p: DVec2, a: DVec2, b: DVec2) -> (f64, f64) {
    let d = b - a;
    let length2 = d.length_squared();
    if length2 == 0. {
        return (0., (p - a).length());
    }
    (
        (p - a).dot(d) / length2,
        cross(d, p - a).abs() / length2.sqrt(),
    )
}

/// Whether `p` lies on the open segment `a b`: within `eps` of it and
/// farther than `eps` from both ends.
fn on(p: DVec2, a: DVec2, b: DVec2, eps: f64) -> Option<f64> {
    let (t, distance) = project(p, a, b);
    let length = (b - a).length();
    (distance <= eps && t * length > eps && (1. - t) * length > eps).then_some(t)
}

/// The source edges of a face that bound its patches, each once, with the
/// patch on the left of `a -> b` and on its right. An edge inside a patch
/// (the same slot and the same interpolation on both sides) is no edge of
/// the overlay.
fn source_edges<'a>(
    triangles: &[[usize; 3]],
    patch: &[usize],
    budget: &'a Budget,
) -> Result<Array<'a, ([usize; 2], [Option<usize>; 2])>> {
    let count = triangles.len().checked_mul(3).ok_or(Error::Layout)?;
    let mut sides = budget.array("bevel source triangle sides", count, |i| {
        let t = i / 3;
        let (a, b) = (triangles[t][i % 3], triangles[t][(i + 1) % 3]);
        ([a.min(b), a.max(b)], usize::from(a > b), t)
    })?;
    sides.sort_unstable();
    let edges = || {
        sides.chunk_by(|a, b| a.0 == b.0).filter_map(|group| {
            let mut pair = [None; 2];
            for &(_, side, t) in group {
                pair[side] = Some(patch[t]);
            }
            (pair[0].is_none() || pair[0] != pair[1]).then_some((group[0].0, pair))
        })
    };
    let mut result = budget.buffer("bevel source patch edges", edges().count())?;
    result.extend(edges());
    Ok(result)
}

/// The splits of every outline edge: source vertices on it and crossings of
/// source edges, by parameter from the edge's start, in order. Edges whose
/// ends are both unmoved source vertices are source edges and have none.
pub(super) fn splits<'a>(
    source: &[DVec2],
    triangles: &[[usize; 3]],
    patch: &[usize],
    rings: &[Vec<RingVertex>],
    eps: f64,
    budget: &'a Budget,
) -> Result<Array<'a, Array<'a, Array<'a, (f64, Split)>>>> {
    let edges = source_edges(triangles, patch, budget)?;
    let all = source
        .iter()
        .copied()
        .chain(rings.iter().flatten().map(|v| v.at));
    let mut grid = Grid::new(
        all,
        edges.len(),
        eps,
        |i| {
            let [a, b] = edges[i].0;
            (source[a], source[b])
        },
        budget,
    )?;
    let mut output = budget.buffer("bevel split rings", rings.len())?;
    for ring in rings {
        let mut edges_out = budget.buffer("bevel split edges", ring.len())?;
        for k in 0..ring.len() {
            let (p, q) = (ring[k], ring[(k + 1) % ring.len()]);
            if p.source.is_some() && q.source.is_some() {
                edges_out.push(budget.buffer("bevel outline splits", 0)?);
                continue;
            }
            let length = (q.at - p.at).length();
            let mut found = budget.buffer("bevel split candidates", 0)?;
            for &e in grid.near(p.at, q.at, eps) {
                let [s0, s1] = edges[e].0;
                if [p.source, q.source]
                    .iter()
                    .any(|v| *v == Some(s0) || *v == Some(s1))
                {
                    continue;
                }
                let mut touched = false;
                for s in [s0, s1] {
                    if let Some(t) = on(source[s], p.at, q.at, eps) {
                        found.try_push(
                            "bevel split candidates",
                            (t, Split::Source(s), found.len()),
                        )?;
                        touched = true;
                    } else if (source[s] - p.at).length() <= eps
                        || (source[s] - q.at).length() <= eps
                    {
                        touched = true;
                    }
                }
                if touched
                    || on(p.at, source[s0], source[s1], eps).is_some()
                    || on(q.at, source[s0], source[s1], eps).is_some()
                {
                    continue;
                }
                let side = |x: DVec2, a: DVec2, b: DVec2| cross(b - a, x - a) / (b - a).length();
                let (o1, o2) = (side(source[s0], p.at, q.at), side(source[s1], p.at, q.at));
                let (o3, o4) = (
                    side(p.at, source[s0], source[s1]),
                    side(q.at, source[s0], source[s1]),
                );
                if o1.abs() > eps
                    && o2.abs() > eps
                    && o3.abs() > eps
                    && o4.abs() > eps
                    && (o1 > 0.) != (o2 > 0.)
                    && (o3 > 0.) != (o4 > 0.)
                {
                    found.try_push(
                        "bevel split candidates",
                        (o3 / (o3 - o4), Split::Crossing, found.len()),
                    )?;
                }
            }
            found.sort_unstable_by(|x, y| x.0.total_cmp(&y.0).then(x.2.cmp(&y.2)));
            // Splits closer than eps are one: a source vertex wins.
            let mut kept = budget.buffer::<(f64, Split)>("bevel outline splits", 0)?;
            for &(t, split, _) in &found {
                if t * length <= eps || (1. - t) * length <= eps {
                    continue;
                }
                match kept.last_mut() {
                    Some(last) if (t - last.0) * length <= eps => {
                        if let (Split::Crossing, Split::Source(_)) = (last.1, split) {
                            *last = (t, split);
                        }
                    }
                    _ => kept.try_push("bevel outline splits", (t, split))?,
                }
            }
            #[cfg(test)]
            work::SPLITS.with(|c| c.set(c.get() + kept.len() as u64));
            edges_out.push(kept);
        }
        output.push(edges_out);
    }
    Ok(output)
}

/// The cells of the overlay. `rings` hold every split as a vertex, so no
/// source edge crosses an outline edge away from a vertex.
pub(super) fn cells<'a>(
    source: &[DVec2],
    triangles: &[[usize; 3]],
    patch: &[usize],
    rings: &[Vec<RingVertex>],
    eps: f64,
    budget: &'a Budget,
) -> Result<Array<'a, Cell<'a>>> {
    // Vertices: the source points, then the ring vertices that are not
    // source vertices. A ring vertex within eps of a source vertex takes
    // its place (the ring's position is the one strips and neighbours
    // share); two ring vertices that close mean the outline touches itself.
    let n = source.len();
    let vertices = n
        .checked_add(
            rings
                .iter()
                .flatten()
                .filter(|v| v.source.is_none())
                .count(),
        )
        .ok_or(Error::Layout)?;
    let mut position = budget.buffer("bevel overlay positions", vertices)?;
    position.extend(source.iter().copied());
    let mut name = budget.buffer("bevel overlay vertex names", vertices)?;
    name.extend((0..n).map(Vertex::Source));
    let mut of_ring = budget.buffer("bevel overlay rings", rings.len())?;
    for (r, ring) in rings.iter().enumerate() {
        let mut ids = budget.buffer("bevel overlay ring vertices", ring.len())?;
        for (k, v) in ring.iter().enumerate() {
            ids.push(match v.source {
                Some(s) => {
                    name[s] = Vertex::Ring(r, k);
                    s
                }
                None => {
                    position.push(v.at);
                    name.push(Vertex::Ring(r, k));
                    position.len() - 1
                }
            });
        }
        of_ring.push(ids);
    }
    let edges = source_edges(triangles, patch, budget)?;
    let count = of_ring
        .iter()
        .try_fold(0usize, |n, ring| n.checked_add(ring.len()))
        .ok_or(Error::Layout)?;
    let mut ring_edges = budget.buffer("bevel overlay ring sides", count)?;
    ring_edges.extend(
        of_ring
            .iter()
            .flat_map(|ids| (0..ids.len()).map(move |k| (ids[k], ids[(k + 1) % ids.len()]))),
    );
    let segments = edges
        .len()
        .checked_add(ring_edges.len())
        .ok_or(Error::Layout)?;
    let ends = |s: usize| -> (usize, usize) {
        if s < edges.len() {
            (edges[s].0[0], edges[s].0[1])
        } else {
            ring_edges[s - edges.len()]
        }
    };
    let mut grid = Grid::new(
        position.iter().copied(),
        segments,
        eps,
        |s| {
            let (a, b) = ends(s);
            (position[a], position[b])
        },
        budget,
    )?;
    // Prefix lengths give the distance along either arc in constant time.
    let mut reach = budget.buffer("bevel overlay ring lengths", rings.len())?;
    for ring in rings {
        let n = ring.len();
        let mut distances = budget.buffer("bevel overlay arc lengths", n.checked_add(1).ok_or(Error::Layout)?)?;
        distances.push(0.);
        for k in 0..n {
            distances.push(distances[k] + (ring[(k + 1) % n].at - ring[k].at).length());
        }
        reach.push(distances);
    }
    // The length along ring `r` from corner `i` forward to corner `j`.
    let along = |r: usize, i: usize, j: usize| {
        let t = &reach[r];
        if j >= i {
            t[j] - t[i]
        } else {
            t[t.len() - 1] - t[i] + t[j]
        }
    };
    // Merge: every vertex within eps of another takes one representative,
    // a ring vertex where there is one.
    let mut rep = budget.array(
        "bevel overlay vertex representatives",
        position.len(),
        |i| i,
    )?;
    fn find(rep: &mut [usize], mut x: usize) -> usize {
        while rep[x] != x {
            rep[x] = rep[rep[x]];
            x = rep[x];
        }
        x
    }
    for v in n..position.len() {
        for &s in grid.near(position[v], position[v], eps) {
            let (a, b) = ends(s);
            for u in [a, b] {
                if u != v && (position[u] - position[v]).length() <= eps {
                    let (ru, rv) = (find(&mut rep, u), find(&mut rep, v));
                    if ru == rv {
                        continue;
                    }
                    let ring = |x: usize| matches!(name[x], Vertex::Ring(..));
                    // Corners of one ring this close, joined along it by
                    // edges shorter than the packing precision (as a
                    // boolean can leave), are a wiggle, not a contact: the
                    // strips and faces beside them keep every corner, and
                    // so does the overlay.
                    let neighbours = match (name[ru], name[rv]) {
                        (Vertex::Ring(r, i), Vertex::Ring(q, j)) if r == q => {
                            // Joined along the ring, either way round, by
                            // edges whose whole length is within the
                            // precision, however many there are.
                            along(r, i, j) <= 4. * eps || along(r, j, i) <= 4. * eps
                        }
                        _ => false,
                    };
                    if neighbours {
                        continue;
                    }
                    if ring(ru) && ring(rv) {
                        bail!(
                            "the inset outline touches itself: {:?} at {} and {:?} at {}",
                            name[ru],
                            position[ru],
                            name[rv],
                            position[rv]
                        );
                    }
                    if ring(ru) {
                        rep[rv] = ru;
                    } else {
                        rep[ru] = rv;
                    }
                }
            }
        }
    }
    for v in 0..position.len() {
        rep[v] = find(&mut rep, v);
    }
    // Split every segment at the vertices on it.
    let mut on_segment =
        budget.array("bevel overlay segment splits", segments, |_| budget.empty())?;
    for v in 0..position.len() {
        if rep[v] != v {
            continue;
        }
        for &s in grid.near(position[v], position[v], eps) {
            let (a, b) = ends(s);
            let (a, b) = (rep[a], rep[b]);
            if a == v || b == v || a == b {
                continue;
            }
            if let Some(t) = on(position[v], position[a], position[b], eps) {
                on_segment[s].try_push("bevel overlay split points", (t, v))?;
            }
        }
    }
    // A source edge that still crosses an outline edge was missed by the
    // splits: the overlay would be wrong, so refuse.
    for (r, &(a, b)) in ring_edges.iter().enumerate() {
        let (a, b) = (rep[a], rep[b]);
        for &s in grid.near(position[a], position[b], eps) {
            if s >= edges.len() {
                continue;
            }
            let [c, d] = edges[s].0.map(|x| rep[x]);
            if [c, d].contains(&a) || [c, d].contains(&b) {
                continue;
            }
            let side = |x: DVec2, p: DVec2, q: DVec2| cross(q - p, x - p) / (q - p).length();
            let (pa, pb, pc, pd) = (position[a], position[b], position[c], position[d]);
            let o = [
                side(pc, pa, pb),
                side(pd, pa, pb),
                side(pa, pc, pd),
                side(pb, pc, pd),
            ];
            if o.iter().all(|x| x.abs() > eps)
                && (o[0] > 0.) != (o[1] > 0.)
                && (o[2] > 0.) != (o[3] > 0.)
            {
                bail!("a source edge crosses edge {r} of the inset outline away from its splits");
            }
        }
    }
    // Sub-edges with their labels: for the direction low -> high, the source
    // triangles on its left and right (a sliver collapsed between two source
    // edges cancels), and whether the inset face is on its left.
    #[derive(Clone, Copy, Default)]
    struct Label {
        left: Option<usize>,
        right: Option<usize>,
        inside_left: Option<bool>,
    }
    let mut events = budget.empty();
    for s in 0..segments {
        let (a, b) = ends(s);
        let middle = &mut on_segment[s];
        middle.sort_unstable_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
        let mut u = rep[a];
        for v in middle.iter().map(|x| x.1).chain(std::iter::once(rep[b])) {
            if u == v {
                continue;
            }
            let forward = u < v;
            let label = if s < edges.len() {
                let [l, r] = edges[s].1;
                let (left, right) = if forward { (l, r) } else { (r, l) };
                Label {
                    left,
                    right,
                    inside_left: None,
                }
            } else {
                Label {
                    inside_left: Some(forward),
                    ..Label::default()
                }
            };
            events.try_push(
                "bevel overlay directed subedges",
                ((u.min(v), u.max(v)), label),
            )?;
            u = v;
        }
    }
    events.sort_unstable_by_key(|e| e.0);
    let groups = || events.chunk_by(|a, b| a.0 == b.0);
    let mut labels = budget.buffer("bevel overlay subedge labels", groups().count())?;
    for group in groups() {
        let mut label = Label::default();
        for &(_, side) in group {
            if let Some(inside) = side.inside_left {
                if label.inside_left.is_some_and(|v| v != inside) {
                    bail!("the inset outline doubles back on itself");
                }
                label.inside_left = Some(inside);
            }
            for (candidate, dest, left) in [
                (side.left, &mut label.left, true),
                (side.right, &mut label.right, false),
            ] {
                if let Some(t) = candidate {
                    if group
                        .iter()
                        .any(|(_, other)| (if left { other.right } else { other.left }) == Some(t))
                    {
                        continue;
                    }
                    if dest.replace(t).is_some() {
                        bail!("source triangles overlap in the face");
                    }
                }
            }
        }
        if label.left.is_some() || label.right.is_some() || label.inside_left.is_some() {
            labels.push((group[0].0, label));
        }
    }
    drop((events, on_segment));
    let half = labels.len().checked_mul(2).ok_or(Error::Layout)?;
    let from = |h: usize| {
        if h % 2 == 0 {
            labels[h / 2].0.0
        } else {
            labels[h / 2].0.1
        }
    };
    let to = |h: usize| {
        if h % 2 == 0 {
            labels[h / 2].0.1
        } else {
            labels[h / 2].0.0
        }
    };
    let angle = |h: usize| {
        let d = position[to(h)] - position[from(h)];
        d.y.atan2(d.x)
    };
    let mut around = budget.array("bevel overlay angular adjacency", half, |h| h)?;
    around.sort_unstable_by(|&a, &b| {
        from(a)
            .cmp(&from(b))
            .then_with(|| angle(a).total_cmp(&angle(b)))
            .then(a.cmp(&b))
    });
    let mut next = budget.array("bevel overlay half-edge successors", half, |_| 0)?;
    for fan in around.chunk_by(|&a, &b| from(a) == from(b)) {
        for (i, &h) in fan.iter().enumerate() {
            next[h ^ 1] = fan[(i + fan.len() - 1) % fan.len()];
        }
    }
    drop(around);
    let mut face_of = budget.array("bevel overlay half-edge faces", half, |_| usize::MAX)?;
    let mut cycles = budget.empty();
    for h in 0..half {
        if face_of[h] != usize::MAX {
            continue;
        }
        let mut cycle = budget.empty();
        let mut x = h;
        loop {
            face_of[x] = cycles.len();
            cycle.try_push("bevel overlay cycle sides", x)?;
            x = next[x];
            if x == h {
                break;
            }
            if cycle.len() > half {
                bail!("the overlay of the face does not close");
            }
        }
        cycles.try_push("bevel overlay cycles", cycle)?;
    }
    let area = |cycle: &[usize]| -> f64 {
        cycle
            .iter()
            .map(|&h| cross(position[from(h)], position[to(h)]))
            .sum::<f64>()
            / 2.
    };
    let areas = budget.array("bevel overlay cycle areas", cycles.len(), |c| {
        area(&cycles[c])
    })?;
    // Half-edge labels from the low -> high labels.
    let inside_of = |h: usize| {
        let l = &labels[h / 2].1;
        l.inside_left.map(|i| if h % 2 == 0 { i } else { !i })
    };
    let triangle_of = |h: usize| -> Option<Option<usize>> {
        let l = &labels[h / 2].1;
        if l.left.is_none() && l.right.is_none() {
            return None;
        }
        let (left, right) = (l.left, l.right);
        Some(if h % 2 == 0 { left } else { right })
    };
    // Components: the outer cycle of one component nested in a face of
    // another is a hole of that face.
    let mut component = budget.array("bevel overlay components", position.len(), |i| i)?;
    for &((a, b), _) in &labels {
        let (ra, rb) = (find(&mut component, a), find(&mut component, b));
        component[ra] = rb;
    }
    let comp = budget.array("bevel overlay cycle components", cycles.len(), |c| {
        find(&mut component, from(cycles[c][0]))
    })?;
    let mut by_component = budget.array("bevel overlay component cycles", cycles.len(), |c| c)?;
    by_component.sort_unstable_by_key(|&c| (comp[c], c));
    let polygon = |c: usize| cycles[c].iter().map(|&h| position[from(h)]);
    let inside_polygon = |p: DVec2, c: usize| {
        let mut winding = false;
        let poly = &cycles[c];
        for i in 0..poly.len() {
            let (a, b) = (
                position[from(poly[i])],
                position[from(poly[(i + 1) % poly.len()])],
            );
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                winding = !winding;
            }
        }
        winding
    };
    let mut holes = budget.array("bevel overlay holes", cycles.len(), |_| budget.empty())?;
    if by_component
        .first()
        .zip(by_component.last())
        .is_some_and(|(&a, &b)| comp[a] != comp[b])
    {
        // Each component's outer cycle is its most negative one.
        for cs in by_component.chunk_by(|&a, &b| comp[a] == comp[b]) {
            let outer = *cs
                .iter()
                .min_by(|&&a, &&b| areas[a].total_cmp(&areas[b]))
                .unwrap();
            let probe = position[from(cycles[outer][0])];
            let host = (0..cycles.len())
                .filter(|&c| areas[c] > 0. && comp[c] != comp[outer])
                .filter(|&c| inside_polygon(probe, c))
                .min_by(|&a, &b| areas[a].total_cmp(&areas[b]));
            if let Some(host) = host {
                holes[host].try_push("bevel overlay inner cycles", outer)?;
            }
        }
    }
    // Inside the inset face, and the source triangle, for every bounded
    // cycle: from its own edges where they say, else from neighbours across
    // edges that do not change it.
    let bounded = || (0..cycles.len()).filter(|&c| areas[c] > 0.);
    let boundary = |c: usize| {
        cycles[c]
            .iter()
            .copied()
            .chain(holes[c].iter().flat_map(|&h| cycles[h].iter().copied()))
    };
    let mut inside = budget.array("bevel overlay winding labels", cycles.len(), |_| None)?;
    let mut triangle = budget.array("bevel overlay source triangles", cycles.len(), |_| None)?;
    for c in bounded() {
        for h in boundary(c) {
            if let Some(i) = inside_of(h) {
                if inside[c].is_some_and(|j| j != i) {
                    bail!("the inset outline crosses itself");
                }
                inside[c] = Some(i);
            }
            match triangle_of(h) {
                Some(Some(t)) => triangle[c] = Some(t),
                // Outside the source face, beyond one of its outline edges:
                // values continue from the triangle across it.
                Some(None) if triangle[c].is_none() => {
                    if let Some(Some(t)) = triangle_of(h ^ 1) {
                        triangle[c] = Some(t);
                    }
                }
                _ => {}
            }
        }
    }
    // Propagate across edges that leave a property unchanged.
    let face_across = |h: usize| -> Option<usize> {
        let twin = h ^ 1;
        let f = face_of[twin];
        if areas[f] > 0. {
            return Some(f);
        }
        holes.iter().position(|hs| hs.contains(&f))
    };
    loop {
        let mut changed = false;
        for c in bounded() {
            if inside[c].is_some() && triangle[c].is_some() {
                continue;
            }
            for h in boundary(c) {
                let Some(other) = face_across(h) else {
                    continue;
                };
                if inside[c].is_none() && inside_of(h).is_none() && inside[other].is_some() {
                    inside[c] = inside[other];
                    changed = true;
                }
                if triangle[c].is_none() && triangle_of(h).is_none() && triangle[other].is_some() {
                    triangle[c] = triangle[other];
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let locate = |p: DVec2| -> Option<usize> {
        triangles
            .iter()
            .enumerate()
            .map(|(t, tri)| {
                let [a, b, c] = tri.map(|v| source[v]);
                let whole = cross(b - a, c - a);
                let depth = [
                    cross(b - p, c - p),
                    cross(c - p, a - p),
                    cross(a - p, b - p),
                ]
                .into_iter()
                .map(|w| w / whole)
                .fold(f64::INFINITY, f64::min);
                (t, depth)
            })
            .max_by(|x, y| x.1.total_cmp(&y.1))
            .map(|(t, _)| patch[t])
    };
    let mut cells = budget.buffer(
        "bevel overlay cells",
        bounded().filter(|&c| inside[c] == Some(true)).count(),
    )?;
    let mut covered = 0.;
    for c in bounded() {
        if inside[c] != Some(true) {
            continue;
        }
        let mut rings_of_cell = budget.buffer("bevel overlay cell rings", 1 + holes[c].len())?;
        for ring in std::iter::once(c).chain(holes[c].iter().copied()) {
            rings_of_cell.push(budget.array(
                "bevel overlay cell corners",
                cycles[ring].len(),
                |i| name[from(cycles[ring][i])],
            )?);
        }
        let t = match triangle[c] {
            Some(t) => t,
            None => {
                let centre = polygon(c).sum::<DVec2>() / cycles[c].len() as f64;
                locate(centre).expect("a face has source triangles")
            }
        };
        covered += areas[c] + holes[c].iter().map(|&h| areas[h]).sum::<f64>();
        cells.push(Cell {
            rings: rings_of_cell,
            patch: t,
        });
    }
    // The cells tile the inset face.
    let outline: f64 = of_ring
        .iter()
        .map(|ids| {
            (0..ids.len())
                .map(|k| {
                    cross(
                        position[rep[ids[k]]],
                        position[rep[ids[(k + 1) % ids.len()]]],
                    )
                })
                .sum::<f64>()
                / 2.
        })
        .sum();
    let perimeter: f64 = of_ring
        .iter()
        .map(|ids| {
            (0..ids.len())
                .map(|k| (position[ids[(k + 1) % ids.len()]] - position[ids[k]]).length())
                .sum::<f64>()
        })
        .sum();
    if (covered - outline).abs() > 4. * eps * perimeter + 1e-9 * outline.abs() {
        bail!("the overlay of the face covers {covered} of its {outline}");
    }
    Ok(cells)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(points: &[[f64; 2]], sources: &[Option<usize>]) -> Vec<RingVertex> {
        points
            .iter()
            .zip(sources)
            .map(|(p, s)| RingVertex {
                at: DVec2::from_array(*p),
                source: *s,
            })
            .collect()
    }

    /// A fan of four triangles about a centre, inset by 0.1 on every side:
    /// four cells, one in each triangle, meeting at the centre, and no splits
    /// (each inset corner lies on a spoke).
    #[test]
    fn an_inset_fan_keeps_its_centre() {
        let source: Vec<DVec2> = [[0., 0.], [1., -1.], [1., 1.], [-1., 1.], [-1., -1.]]
            .map(DVec2::from_array)
            .to_vec();
        let triangles = [[0, 1, 2], [0, 2, 3], [0, 3, 4], [0, 4, 1]];
        let inset = ring(
            &[[0.9, -0.9], [0.9, 0.9], [-0.9, 0.9], [-0.9, -0.9]],
            &[None; 4],
        );
        let eps = 1e-9;
        let rings = vec![inset];
        let patch = [0, 1, 2, 3];
        let budget = Budget::new(usize::MAX);
        let splits = splits(&source, &triangles, &patch, &rings, eps, &budget).unwrap();
        assert!(splits.iter().flatten().all(|s| s.is_empty()), "{splits:?}");
        let cells = cells(&source, &triangles, &patch, &rings, eps, &budget).unwrap();
        assert_eq!(cells.len(), 4);
        for cell in &cells {
            assert_eq!(cell.rings.len(), 1);
            assert!(cell.rings[0].contains(&Vertex::Source(0)), "{cell:?}");
        }
    }

    #[test]
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn overlay_cells_fit_the_measured_allocator_boundary() {
        crate::modelling::bevel_count_tests::process_heap::isolated(
            "modelling::bevel::overlay::tests::overlay_cells_fit_the_measured_allocator_boundary",
            |heap| {
                let source =
                    [[0., 0.], [1., -1.], [1., 1.], [-1., 1.], [-1., -1.]].map(DVec2::from_array);
                let triangles = [[0, 1, 2], [0, 2, 3], [0, 3, 4], [0, 4, 1]];
                let rings = [ring(
                    &[[0.9, -0.9], [0.9, 0.9], [-0.9, 0.9], [-0.9, -0.9]],
                    &[None; 4],
                )];
                let build = |budget: &Budget| -> Result<()> {
                    let output = cells(&source, &triangles, &[0, 1, 2, 3], &rings, 1e-9, budget)?;
                    assert_eq!(output.len(), 4);
                    Ok(())
                };
                let baseline = heap.baseline();
                let unlimited = Budget::new(usize::MAX);
                let output =
                    cells(&source, &triangles, &[0, 1, 2, 3], &rings, 1e-9, &unlimited).unwrap();
                let (live, high) = heap.read();
                assert_eq!(live - baseline, usize::MAX - unlimited.available());
                drop(output);
                let bytes = high - baseline;
                build(&Budget::new(bytes)).unwrap();
                let short = Budget::new(bytes - 1);
                let err = build(&short).unwrap_err();
                assert!(matches!(
                    err.downcast_ref::<Error>(),
                    Some(Error::Capacity { .. })
                ));
                drop(err);
                assert_eq!(short.available(), bytes - 1);
                assert_eq!(heap.read().0, baseline);
            },
        );
    }

    /// A unit square split by the diagonal (1,0)-(0,1), inset by 0.2 on its
    /// bottom and left edges (its far corner unmoved): the diagonal crosses
    /// the inset bottom edge at x = 0.8 and the inset left edge at y = 0.8,
    /// and each triangle keeps one cell.
    #[test]
    fn a_crossing_splits_the_outline() {
        let source: Vec<DVec2> = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]]
            .map(DVec2::from_array)
            .to_vec();
        let triangles = [[0, 1, 3], [1, 2, 3]];
        let rings = vec![ring(
            &[[0.2, 0.2], [1., 0.2], [1., 1.], [0.2, 1.]],
            &[None, None, Some(2), None],
        )];
        let eps = 1e-9;
        let patch = [0, 1];
        let budget = Budget::new(usize::MAX);
        let s = splits(&source, &triangles, &patch, &rings, eps, &budget).unwrap();
        assert_eq!(s[0][0].len(), 1);
        assert!((s[0][0][0].0 - 0.75).abs() < 1e-12, "{s:?}");
        assert_eq!(s[0][3].len(), 1);
        let mut with = rings[0].clone();
        with.insert(
            4,
            RingVertex {
                at: DVec2::new(0.2, 0.8),
                source: None,
            },
        );
        with.insert(
            1,
            RingVertex {
                at: DVec2::new(0.8, 0.2),
                source: None,
            },
        );
        let two = cells(&source, &triangles, &patch, &[with.clone()], eps, &budget).unwrap();
        assert_eq!(two.len(), 2);
        let mut by_patch: Vec<usize> = two.iter().map(|c| c.patch).collect();
        by_patch.sort();
        assert_eq!(by_patch, vec![0, 1]);
        // One patch: the diagonal is no edge, nothing splits, one cell.
        let one = [0, 0];
        assert!(
            splits(&source, &triangles, &one, &rings, eps, &budget)
                .unwrap()
                .iter()
                .flatten()
                .all(|s| s.is_empty())
        );
        let whole = cells(&source, &triangles, &one, &rings, eps, &budget).unwrap();
        assert_eq!(whole.len(), 1);
    }
}

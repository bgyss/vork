//! Install-time spatial enclosures for finite, authored coefficient programs.
use super::*;
use vork_slang::MediumInputRange;

use vork_slang::registry::{SPATIAL_CELLS as CELLS, SPATIAL_DIMS as DIMS, SPATIAL_HIGH as HIGH,
    SPATIAL_KIND as KIND, SPATIAL_KNOT_WORDS as KNOT_WORDS, SPATIAL_LOW as LOW, SPATIAL_SIDE as SIDE};
pub(super) use vork_slang::registry::{SPATIAL_DATA as HEADER, SPATIAL_TABLE_WORDS as TABLE_WORDS};

pub(super) fn bake(
    prover: &vork_slang::MediumBoundsEvaluator,
    words: &[Option<u32>],
    ranges: &BTreeMap<usize, MediumInputRange>,
    (lo, hi): (Vec3, Vec3),
    world: Option<(Vec3, Vec3)>,
    times: [f32; 2],
    global: f32,
    table: &mut [u32],
) -> bool {
    let extent = hi - lo;
    if global <= 0. || !extent.is_finite() || extent.min_element() <= 0. {
        return false;
    }
    let axes = std::array::from_fn(|i| [lo[i], hi[i]]);
    let world = world.map(|(a, b)| std::array::from_fn(|i| [a[i], b[i]]));
    let absolute = lo.abs().max(hi.abs()).as_dvec3();
    let outer = absolute.length();
    let side = absolute.max_element();
    let shell = |inner: f64| {
        prover
            .shell_bound(words, ranges, axes, world, times, [inner, outer])
            .unwrap_or(global)
            .min(global)
    };
    let mut dims = extent
        .to_array()
        .map(|v| (SIDE as f32 * (v / extent.max_element())).ceil().clamp(1., SIDE as f32) as usize);
    for i in 0..3 {
        table[DIMS + i] = dims[i] as u32;
        table[LOW + i] = lo[i].to_bits();
        table[HIGH + i] = hi[i].to_bits();
    }
    // A shell certificate holds at every longitude and latitude. Grading the
    // radii towards the carrier's axial extent resolves thin atmospheric layers.
    if shell(side * 0.995) < global * 0.75 {
        table[KIND] = 2;
        // Refine the largest remaining radial optical-depth uncertainty.
        // A suffix upper bound applies until the next knot regardless of
        // the refinement priority. Keep the fixed 64-query bake budget.
        let endpoint = side as f32;
        let mut knots = vec![(0f32, shell(0.)), (endpoint, shell(f64::from(endpoint)))];
        while knots.len() < CELLS {
            let split = knots.windows(2).enumerate().filter_map(|(i, pair)| {
                let [(left, high), (right, low)] = pair else { unreachable!() };
                let mid = left + (right - left) * 0.5;
                if !(mid > *left && mid < *right) { return None; }
                let uncertainty = f64::from(right - left) * f64::from((high - low).max(0.));
                Some((i + 1, mid, uncertainty))
            }).max_by(|a, b| a.2.total_cmp(&b.2));
            let Some((i, radius, _)) = split else { break };
            let bound = shell(f64::from(radius)).min(knots[i - 1].1);
            knots.insert(i, (radius, bound));
        }
        // Repeated terminal knots have identical bounds and occupy no shell.
        knots.resize(CELLS, *knots.last().unwrap());
        for (i, (radius, bound)) in knots.into_iter().enumerate() {
            table[HEADER + KNOT_WORDS * i] = radius.to_bits();
            table[HEADER + KNOT_WORDS * i + 1] = bound.to_bits();
        }
        return true;
    }
    // A high, thin deck can vary solely with world height even when its
    // longest sides are horizontal. Probe the outer eighths of each world
    // axis. Choose slabs only when they prove a tighter rate than the whole
    // carrier. Use full local coordinates for every world-space proof.
    let whole = prover
        .extinction_bound(words, ranges, axes, world, times)
        .unwrap_or(global)
        .min(global);
    let mut world_axis = None;
    let mut best = whole * 0.75;
    if let Some(domain) = world {
        for axis in 0..3 {
            let [low, high] = domain[axis];
            let width = high - low;
            if !(width > 0. && width.is_finite()) {
                continue;
            }
            for interval in [[low, low + width * 0.125], [high - width * 0.125, high]] {
                let mut slab = domain;
                slab[axis] = interval;
                let ceiling = prover
                    .extinction_bound(words, ranges, axes, Some(slab), times)
                    .unwrap_or(global);
                if ceiling < best {
                    best = ceiling;
                    world_axis = Some(axis);
                }
            }
        }
    }
    let (lo, hi) = if let Some(axis) = world_axis {
        let domain = world.unwrap();
        dims = [1; 3];
        // A normal crossing of an optically thin deck warrants only a few
        // slabs; grazing rays can still spend a long distance inside one.
        let optical_extent = global * (domain[axis][1] - domain[axis][0]);
        dims[axis] = (2. * optical_extent).ceil().clamp(2., 16.) as usize;
        let low = Vec3::from_array(domain.map(|p| p[0]));
        let high = Vec3::from_array(domain.map(|p| p[1]));
        if !(high - low).is_finite() || (high - low).min_element() <= 0. {
            return false;
        }
        table[KIND] = 3;
        (low, high)
    } else {
        table[KIND] = 1;
        (lo, hi)
    };
    for i in 0..3 {
        table[DIMS + i] = dims[i] as u32;
        table[LOW + i] = lo[i].to_bits();
        table[HIGH + i] = hi[i].to_bits();
    }
    let mut useful = false;
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                let cell = [x, y, z];
                // Overlap the domains at faces. The GPU verifies the ray span
                // against this padding before consuming the cell's rate.
                let pos = std::array::from_fn(|i| {
                    let step = (f64::from(hi[i]) - f64::from(lo[i])) / dims[i] as f64;
                    let a = f64::from(lo[i]) + (cell[i] as f64 - 0.25) * step;
                    let b = f64::from(lo[i]) + (cell[i] as f64 + 1.25) * step;
                    [(a as f32).next_down(), (b as f32).next_up()]
                });
                let (local, world) = if world_axis.is_some() {
                    (axes, Some(pos))
                } else {
                    (pos, world)
                };
                let value = prover
                    .extinction_bound(words, ranges, local, world, times)
                    .unwrap_or(global)
                    .min(global);
                table[HEADER + x + dims[0] * (y + dims[1] * z)] = value.to_bits();
                useful |= value < global * 0.75;
            }
        }
    }
    useful
}

pub(crate) fn init_dense(table: &mut [u32]) {
    table[KIND] = 1;
    table[DIMS..LOW].fill(SIDE as u32);
    table[LOW..HIGH].fill((-1f32).to_bits());
    table[HIGH..HEADER].fill(1f32.to_bits());
    // Until the first matching grid publication, the carrier ceiling applies.
    table[HEADER..HEADER + CELLS].fill(f32::MAX.to_bits());
}

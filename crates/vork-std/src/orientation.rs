//! Filtered exact signs for finite binary32 geometry.
use lyon_path::math::Point;

fn sign(value: f64) -> i8 {
    i8::from(value > 0.) - i8::from(value < 0.)
}

/// The products of two binary32 coordinates are exact in binary64. Sum them
/// with an error-free floating-point expansion when cancellation is possible.
/// TwoSum and expansion addition follow Shewchuk's public-domain predicates.
fn exact_sum(terms: impl IntoIterator<Item = f64>, expansion: &mut [f64]) -> i8 {
    let mut len = 0;
    for mut sum in terms {
        let mut kept = 0;
        for i in 0..len {
            let term = expansion[i];
            let rounded = sum + term;
            let virtual_term = rounded - sum;
            let error = (sum - (rounded - virtual_term)) + (term - virtual_term);
            if error != 0. {
                expansion[kept] = error;
                kept += 1;
            }
            sum = rounded;
        }
        if sum != 0. || kept == 0 {
            expansion[kept] = sum;
            kept += 1;
        }
        len = kept;
    }
    sign(expansion[len - 1])
}

fn cross_terms(a: Point, b: Point) -> [f64; 2] {
    [
        f64::from(a.x) * f64::from(b.y),
        -f64::from(a.y) * f64::from(b.x),
    ]
}

pub(crate) fn orient(a: Point, b: Point, c: Point) -> i8 {
    let [ax, ay] = a.to_array().map(f64::from);
    let [bx, by] = b.to_array().map(f64::from);
    let [cx, cy] = c.to_array().map(f64::from);
    let left = (ax - cx) * (by - cy);
    let right = (ay - cy) * (bx - cx);
    let det = left - right;
    // Allow for rounding in both differences, the products and the subtraction.
    if det.abs() > 4. * f64::EPSILON * (left.abs() + right.abs()) || (left == 0. && right == 0.) {
        return sign(det);
    }
    exact_sum(
        [(a, b), (b, c), (c, a)]
            .into_iter()
            .flat_map(|(a, b)| cross_terms(a, b)),
        &mut [0.; 6],
    )
}

/// Compare a vertex ordinate with the exact midpoint ordinate of a segment.
pub(crate) fn above_midpoint(y: f32, [a, b]: [Point; 2]) -> bool {
    let [y, a, b] = [y, a.y, b.y].map(f64::from);
    if y <= a.min(b) || y >= a.max(b) {
        return y >= a.max(b) && (y > a || y > b);
    }
    exact_sum([a, b, -2. * y], &mut [0.; 3]) < 0
}

/// Sign of twice the determinant at the exact midpoint, distributed over its
/// endpoints so a rounded midpoint can never move across a nearby edge.
pub(crate) fn orient_midpoint(a: Point, b: Point, [c, d]: [Point; 2]) -> i8 {
    let [u, v] = cross_terms(a, b);
    exact_sum(
        [2. * u, 2. * v].into_iter().chain(
            [(b, c), (c, a), (b, d), (d, a)]
                .into_iter()
                .flat_map(|(a, b)| cross_terms(a, b)),
        ),
        &mut [0.; 10],
    )
}

/// A simple ring has its winding at its lexicographically least point.
pub(crate) fn winding(contour: &[Point]) -> i8 {
    let i = (0..contour.len())
        .min_by(|&i, &j| {
            let (a, b) = (contour[i], contour[j]);
            a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y))
        })
        .unwrap();
    let n = contour.len();
    orient(contour[(i + n - 1) % n], contour[i], contour[(i + 1) % n])
}

/// Signed shoelace area for glyph outlines, which can cross themselves.
pub(crate) fn area_sign(contour: &[Point]) -> i8 {
    let terms = || {
        contour
            .iter()
            .zip(contour.iter().cycle().skip(1))
            .flat_map(|(&a, &b)| cross_terms(a, b))
    };
    let (sum, magnitude) = terms().fold((0., 0.), |(s, m), t| (s + t, m + t.abs()));
    if sum.abs() > (2 * contour.len()) as f64 * f64::EPSILON * magnitude {
        return sign(sum);
    }
    exact_sum(terms(), &mut vec![0.; 2 * contour.len()])
}

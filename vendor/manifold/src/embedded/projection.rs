//! A projected edge is a supporting line of the triangle. This gives tight
//! bounds for thin triangles whose axis-aligned boxes cover large areas.
use super::Triangle;
use vork_limits::host::{Array, Budget, Error};

struct Edge {
    ids: [u64; 2],
    start: [f64; 2],
    vector: [f64; 2],
    interior: f64,
}

impl Edge {
    fn det(&self, p: [f64; 2]) -> (f64, f64) {
        let left = self.vector[0] * (p[1] - self.start[1]);
        let right = self.vector[1] * (p[0] - self.start[0]);
        (left - right, 4. * f64::EPSILON * (left.abs() + right.abs()))
    }

    fn outside(&self, coords: &[[f64; 3]], axes: [usize; 2], triangle: Triangle) -> bool {
        self.interior != 0.
            && triangle.into_iter().all(|id| {
                if self.ids.contains(&id) {
                    return true;
                }
                let (det, error) = self.det(axes.map(|axis| coords[id as usize][axis]));
                self.interior * det < -error
            })
    }
}

pub(super) struct Projection {
    axes: [usize; 2],
    edges: [Edge; 3],
}

impl Projection {
    pub(super) fn plan(phase: &mut vork_limits::host::Phase, faces: usize) -> Result<vork_limits::host::Entry<Self>, Error> {
        phase.array(faces)
    }

    pub(super) fn for_mesh<'a>(
        coords: &[[f64; 3]],
        triangles: &[Triangle],
        room: &'a Budget,
    ) -> Result<Option<Array<'a, Self>>, Error> {
        // In this range nonzero differences and products cannot underflow or
        // overflow, even after cancellation. The error bound covers two
        // rounded differences and one product per term, plus the subtraction.
        // Meshes outside the range go straight to the integer predicates.
        if coords
            .iter()
            .flatten()
            .all(|x| *x == 0. || (1e-60..=1e60).contains(&x.abs()))
        {
            let mut phase = vork_limits::host::Phase::default();
            let rows = Self::plan(&mut phase, triangles.len())?;
            Ok(Some(phase.reserve(room, "Manifold projected triangles")?.fill(
                rows,
                |i| Self::new(coords, triangles[i]),
            )?))
        } else {
            Ok(None)
        }
    }

    fn new(coords: &[[f64; 3]], triangle: Triangle) -> Self {
        let [a, b, c] = triangle.map(|id| coords[id as usize]);
        let axes = [[0, 1], [1, 2], [2, 0]]
            .into_iter()
            .max_by(|x, y| {
                let area = |[i, j]: [usize; 2]| {
                    ((b[i] - a[i]) * (c[j] - a[j]) - (b[j] - a[j]) * (c[i] - a[i])).abs()
                };
                area(*x).total_cmp(&area(*y))
            })
            .unwrap();
        let projected = [a, b, c].map(|p| axes.map(|axis| p[axis]));
        let edges = std::array::from_fn(|i| {
            let j = (i + 1) % 3;
            let mut edge = Edge {
                ids: [triangle[i], triangle[j]],
                start: projected[i],
                vector: std::array::from_fn(|k| projected[j][k] - projected[i][k]),
                interior: 0.,
            };
            let (det, error) = edge.det(projected[(i + 2) % 3]);
            if det.abs() > error {
                edge.interior = det.signum();
            }
            edge
        });
        Self { axes, edges }
    }

    pub(super) fn separates(&self, coords: &[[f64; 3]], other: Triangle) -> bool {
        // If the other triangle lies strictly outside a supporting line
        // except for indexed vertices of this edge, its only possible
        // contact lies in that shared vertex or edge. A collinear vertex
        // with a different index still needs the exact contact test.
        self.edges
            .iter()
            .any(|edge| edge.outside(coords, self.axes, other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_a_shared_edge_but_preserves_geometric_contact() {
        let coords = [
            [0., 0., 0.],
            [4., 0., 0.],
            [0., 4., 0.],
            [0., -4., 0.],
            [2., 0., 0.],
            [1., f64::from_bits(1), 0.],
        ];
        let projection = Projection::new(&coords, [0, 1, 2]);
        assert!(projection.separates(&coords, [1, 0, 3]));
        assert!(!projection.separates(&coords, [0, 4, 3]));
        assert!(
            Projection::for_mesh(&coords, &[[0, 1, 5]], &Budget::new(usize::MAX))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn an_uncertain_sign_cannot_certify_separation() {
        let coords = [
            [0., 0., 0.],
            [1., 1., 0.],
            [0., 1., 0.],
            [2., 2. - f64::EPSILON, 0.],
            [1., 0., 0.],
        ];
        let projection = Projection::new(&coords, [0, 1, 2]);
        assert!(!projection.separates(&coords, [0, 3, 4]));
    }
}

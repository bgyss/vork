//! Conservative bounds for the exact triangle contact test.
use super::Triangle;
use vork_limits::host::{Budget, Error, Phase};

#[derive(Clone, Copy)]
struct Bounds {
    min: [f64; 3],
    max: [f64; 3],
}

impl Bounds {
    fn point(p: [f64; 3]) -> Self {
        Self { min: p, max: p }
    }

    fn union(self, other: Self) -> Self {
        Self {
            min: std::array::from_fn(|k| self.min[k].min(other.min[k])),
            max: std::array::from_fn(|k| self.max[k].max(other.max[k])),
        }
    }

    fn overlaps(self, other: Self) -> bool {
        (0..3).all(|k| self.min[k] <= other.max[k] && other.min[k] <= self.max[k])
    }

    fn center(self, axis: usize) -> f64 {
        self.min[axis] * 0.5 + self.max[axis] * 0.5
    }
}

pub(super) struct Face {
    bounds: Bounds,
    index: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Node {
    bounds: Bounds,
    end: usize,
    children: Option<[usize; 2]>,
}

impl Node {
    fn count(faces: usize) -> usize {
        if faces <= 8 {
            return 1;
        }
        // Median splits give groups differing by at most one face at each
        // depth. At the last complete level, only groups over eight split.
        let groups = 1usize << (faces / 8).ilog2();
        let splits = (faces - 8 * groups).min(groups);
        2 * (groups + splits) - 1
    }

    fn build(nodes: &mut [Self], next: &mut usize, faces: &mut [Face], start: usize) -> usize {
        let here = *next;
        *next += 1;
        let bounds = faces
            .iter()
            .map(|face| face.bounds)
            .reduce(Bounds::union)
            .unwrap();
        let children = if faces.len() <= 8 {
            None
        } else {
            let centers = faces
                .iter()
                .map(|face| Bounds::point(std::array::from_fn(|axis| face.bounds.center(axis))))
                .reduce(Bounds::union)
                .unwrap();
            let axis = (0..3)
                .max_by(|&a, &b| {
                    (centers.max[a] - centers.min[a]).total_cmp(&(centers.max[b] - centers.min[b]))
                })
                .unwrap();
            let mid = faces.len() / 2;
            faces.select_nth_unstable_by(mid, |a, b| {
                a.bounds
                    .center(axis)
                    .total_cmp(&b.bounds.center(axis))
                    .then(a.index.cmp(&b.index))
            });
            let (left, right) = faces.split_at_mut(mid);
            Some([
                Self::build(nodes, next, left, start),
                Self::build(nodes, next, right, start + mid),
            ])
        };
        nodes[here] = Self {
            bounds,
            end: start + faces.len(),
            children,
        };
        here
    }

    fn contact(
        &self,
        nodes: &[Self],
        faces: &[Face],
        query: usize,
        start: usize,
        test: &mut impl FnMut(usize, usize) -> bool,
    ) -> Option<usize> {
        let face = &faces[query];
        if self.end <= query + 1 || !self.bounds.overlaps(face.bounds) {
            return None;
        }
        if let Some([left, right]) = self.children {
            return nodes[left]
                .contact(nodes, faces, query, start, test)
                .or_else(|| nodes[right].contact(nodes, faces, query, nodes[left].end, test));
        }
        faces[start.max(query + 1)..self.end]
            .iter()
            .find_map(|other| {
                (face.bounds.overlaps(other.bounds) && test(face.index, other.index))
                    .then_some(other.index)
            })
    }
}

pub(super) fn plan(phase: &mut Phase, faces: usize) -> Result<(vork_limits::host::Entry<Face>, vork_limits::host::Entry<Node>), Error> {
    Ok((phase.array(faces)?, phase.array(Node::count(faces))?))
}

pub(super) fn first_contact(
    coords: &[[f64; 3]],
    triangles: &[Triangle],
    room: &Budget,
    mut test: impl FnMut(usize, usize) -> bool,
) -> Result<Option<[usize; 2]>, Error> {
    if triangles.len() < 2 {
        return Ok(None);
    }
    let mut phase = Phase::default();
    let (bounds, tree) = plan(&mut phase, triangles.len())?;
    let mut reservation = phase.reserve(room, "Manifold contact bounds")?;
    let mut faces = reservation.fill(bounds, |index| {
        let triangle = triangles[index];
        let [a, b, c] = triangle.map(|id| Bounds::point(coords[id as usize]));
        Face {
            bounds: a.union(b).union(c),
            index,
        }
    })?;
    let mut nodes = reservation.fill(tree, |_| Node {
        bounds: Bounds::point([0.; 3]),
        end: 0,
        children: None,
    })?;
    let mut next = 0;
    Node::build(&mut nodes, &mut next, &mut faces, 0);
    debug_assert_eq!(next, nodes.len());
    Ok(faces.iter().enumerate().find_map(|(query, face)| {
        nodes[0]
            .contact(&nodes, &faces, query, 0, &mut test)
            .map(|other| [face.index, other])
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_layout_matches_uneven_median_splits() {
        fn visited(n: usize) -> usize {
            if n <= 8 {
                1
            } else {
                1 + visited(n / 2) + visited(n - n / 2)
            }
        }
        for n in 1..=2049 {
            assert_eq!(Node::count(n), visited(n), "{n} faces");
        }
    }

    #[test]
    fn visits_overlapping_bounds_once_including_contacts() {
        let coords: Vec<_> = (0..64)
            .flat_map(|i| {
                let x = f64::from((i * 29) % 64);
                let y = f64::from(i % 3);
                [[x, y, 0.], [x + 3., y + 1., 0.], [x + 2., y, 0.]]
            })
            .collect();
        let triangles: Vec<_> = (0..64).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect();
        let mut actual = Vec::new();
        assert!(
            first_contact(&coords, &triangles, &Budget::new(usize::MAX), |a, b| {
                actual.push([a.min(b), a.max(b)]);
                false
            })
            .unwrap()
            .is_none()
        );
        actual.sort_unstable();

        let mut expected = Vec::new();
        for a in 0..triangles.len() {
            for b in a + 1..triangles.len() {
                let [x, y, _] = coords[3 * a];
                let [u, v, _] = coords[3 * b];
                if (x - u).abs() <= 3. && (y - v).abs() <= 1. {
                    expected.push([a, b]);
                }
            }
        }
        assert_eq!(actual, expected);
    }
}

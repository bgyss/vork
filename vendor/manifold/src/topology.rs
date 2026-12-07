//! Checks on indexed topology before the kernel is allowed to simplify a mesh.
use super::{centroid, place, Defect, Invalid};
use vork_limits::host::{Budget, Error};

pub(super) fn check(
    points: &[[f64; 3]],
    triangles: &[[u64; 3]],
    budget: &Budget,
) -> anyhow::Result<()> {
    for (face, &[a, b, c]) in triangles.iter().enumerate() {
        let [p, q, r] = [a, b, c].map(|i| points[i as usize]);
        let u: [f64; 3] = std::array::from_fn(|k| q[k] - p[k]);
        let v: [f64; 3] = std::array::from_fn(|k| r[k] - p[k]);
        let area = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        if !area.iter().all(|x| x.is_finite()) || area == [0.; 3] {
            return Err(Invalid::new(
                Defect::Degenerate,
                format!(
                    "triangle at {} has zero or unrepresentable area",
                    centroid(points, [a, b, c])
                ),
                "replace its degenerate vertices",
                vec![face],
            )
            .into());
        }
    }

    // Reuse one corner permutation for the edge and vertex-link passes.
    let count = triangles.len().checked_mul(3).ok_or(Error::Layout)?;
    let mut corners = budget.array("Manifold topology corners", count, |i| i)?;
    let vertex = |i: usize, offset: usize| triangles[i / 3][(i % 3 + offset) % 3];
    let edge = |i| {
        let (a, b) = (vertex(i, 0), vertex(i, 1));
        (a.min(b), a.max(b))
    };
    corners.sort_unstable_by_key(|&i| edge(i));
    for group in corners.chunk_by(|&a, &b| edge(a) == edge(b)) {
        let (a, b) = edge(group[0]);
        let forward = group.iter().filter(|&&i| vertex(i, 0) == a).count();
        let backward = group.len() - forward;
        if (forward, backward) != (1, 1) {
            let face = group.iter().min().unwrap() / 3;
            return Err(Invalid::new(
                Defect::Open,
                format!(
                    "edge from {} to {} has {forward} forward and {backward} reverse faces",
                    place(points[a as usize]),
                    place(points[b as usize])
                ),
                "close the boundary and orient its two incident faces oppositely",
                vec![face],
            )
            .into());
        }
    }

    corners.sort_unstable_by_key(|&i| (vertex(i, 0), vertex(i, 1)));
    for fan in corners.chunk_by(|&a, &b| vertex(a, 0) == vertex(b, 0)) {
        // Each link has exactly one predecessor and successor after the edge check.
        let mut current = 0;
        let mut visited = 0;
        loop {
            let to = vertex(fan[current], 2);
            current = fan.binary_search_by_key(&to, |&i| vertex(i, 1)).unwrap();
            visited += 1;
            if current == 0 {
                break;
            }
        }
        if visited != fan.len() {
            let face = fan.iter().min().unwrap() / 3;
            return Err(Invalid::new(
                Defect::Pinched,
                format!(
                    "vertex at {} has disconnected face fans",
                    place(points[vertex(fan[0], 0) as usize])
                ),
                "separate the touching shells",
                vec![face],
            )
            .into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topology_corners_fit_exactly_and_release_the_budget() {
        let points = [[0.; 3], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let faces = [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]];
        let bytes = faces.len() * 3 * size_of::<usize>();
        let exact = Budget::new(bytes);
        check(&points, &faces, &exact).unwrap();
        assert_eq!(exact.available(), bytes);
        let short = Budget::new(bytes - 1);
        let err = check(&points, &faces, &short).unwrap_err();
        assert!(
            matches!(err.downcast_ref::<Error>(), Some(Error::Capacity { requested, .. }) if *requested == bytes)
        );
        assert_eq!(short.available(), bytes - 1);
    }
}

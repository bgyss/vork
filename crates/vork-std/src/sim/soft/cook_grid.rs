//! Repair singular voxel contacts on a finer lattice, then coarsen along
//! whole grid planes. Every interface remains conforming and every source
//! triangle intersected by the original voxelizer remains covered.
use super::{Cell, VoxelGrid, check_boundary};
use anyhow::{Context, Result};
use std::collections::BTreeSet;

struct Grid {
    dims: Cell,
    cells: Vec<u8>,
}

impl Grid {
    fn new(dims: Cell) -> Result<Self> {
        let size = dims
            .into_iter()
            .try_fold(1usize, usize::checked_mul)
            .context("adaptive cook grid exceeds addressable memory")?;
        let mut cells = Vec::new();
        cells
            .try_reserve_exact(size)
            .context("cannot allocate adaptive cook grid")?;
        cells.resize(size, 0);
        Ok(Self { dims, cells })
    }
    fn index(&self, c: Cell) -> usize {
        (c[0] * self.dims[1] + c[1]) * self.dims[2] + c[2]
    }
    fn get(&self, c: Cell) -> u8 {
        if (0..3).any(|i| c[i] >= self.dims[i]) {
            0
        } else {
            self.cells[self.index(c)]
        }
    }
    fn set(&mut self, c: Cell, value: u8) {
        let i = self.index(c);
        self.cells[i] = value;
    }
    fn positions(dims: Cell) -> impl Iterator<Item = Cell> {
        (0..dims[0])
            .flat_map(move |x| (0..dims[1]).flat_map(move |y| (0..dims[2]).map(move |z| [x, y, z])))
    }
    fn mask(&self, vertex: Cell) -> u8 {
        let mut mask = 0;
        for k in 0..8 {
            let cell = std::array::from_fn(|i| vertex[i].wrapping_sub(1 - ((k >> i) & 1)));
            mask |= self.get(cell) << k;
        }
        mask
    }
}

// A boundary vertex is regular when its material and empty octants each
// form one face-connected patch on its spherical link.
fn connected(mask: u8) -> bool {
    if mask == 0 {
        return true;
    }
    let mut seen = 1u8 << mask.trailing_zeros();
    loop {
        let mut next = seen;
        for i in 0..8 {
            if seen & (1 << i) != 0 {
                for axis in [1, 2, 4] {
                    next |= 1 << (i ^ axis);
                }
            }
        }
        next &= mask;
        if next == seen {
            return seen == mask;
        }
        seen = next;
    }
}

pub(super) fn regular_links(occupied: &BTreeSet<Cell>, vertices: &BTreeSet<Cell>) -> bool {
    let valid: [bool; 256] = std::array::from_fn(|m| connected(m as u8) && connected(!(m as u8)));
    vertices.iter().all(|v| {
        let mut mask = 0usize;
        for k in 0..8 {
            let c = std::array::from_fn(|i| v[i].wrapping_sub((k >> i) & 1));
            if occupied.contains(&c) {
                mask |= 1 << k;
            }
        }
        valid[mask]
    })
}

fn regularize(grid: &mut Grid, bad: &[bool; 256]) -> bool {
    let mut singular: BTreeSet<_> = Grid::positions(grid.dims.map(|n| n + 1))
        .filter(|&v| bad[grid.mask(v) as usize])
        .collect();
    while let Some(v) = singular.pop_first() {
        let mut best = None;
        for k in 0..8 {
            let c: Cell = std::array::from_fn(|i| v[i].wrapping_sub((k >> i) & 1));
            if (0..3).any(|i| c[i] >= grid.dims[i]) || grid.get(c) != 0 {
                continue;
            }
            let corners: [Cell; 8] =
                std::array::from_fn(|j| std::array::from_fn(|i| c[i] + ((j >> i) & 1)));
            let before = corners
                .iter()
                .filter(|&&u| bad[grid.mask(u) as usize])
                .count();
            grid.set(c, 1);
            let after = corners
                .iter()
                .filter(|&&u| bad[grid.mask(u) as usize])
                .count();
            grid.set(c, 0);
            let mut faces = 0;
            for axis in 0..3 {
                let mut q = c;
                q[axis] = q[axis].wrapping_sub(1);
                faces += grid.get(q);
                q = c;
                q[axis] += 1;
                faces += grid.get(q);
            }
            let rank = (after as i32 - before as i32, 6 - faces, c);
            if best.is_none_or(|old| rank < old) {
                best = Some(rank);
            }
        }
        let Some((delta, _, c)) = best else {
            return false;
        };
        if delta >= 0 {
            return false;
        }
        grid.set(c, 1);
        for j in 0..8 {
            let u = std::array::from_fn(|i| c[i] + ((j >> i) & 1));
            if bad[grid.mask(u) as usize] {
                singular.insert(u);
            } else {
                singular.remove(&u);
            }
        }
    }
    true
}

// Assign each cubical vertex, outgoing edge, face and cell to its low corner.
fn euler_term(mask: u8) -> i32 {
    i32::from(mask != 0)
        - [0xaa, 0xcc, 0xf0]
            .into_iter()
            .filter(|m| mask & m != 0)
            .count() as i32
        + [0x88, 0xa0, 0xc0]
            .into_iter()
            .filter(|m| mask & m != 0)
            .count() as i32
        - i32::from(mask & 0x80 != 0)
}

fn remove_plane(
    grid: &Grid,
    axis: usize,
    cut: usize,
    bad: &[bool; 256],
    euler: &[i32; 256],
) -> Result<Option<Grid>> {
    let mut dims = grid.dims;
    dims[axis] -= 1;
    let mut next = Grid::new(dims)?;
    for c in Grid::positions(dims) {
        let mut q = c;
        if c[axis] >= cut {
            q[axis] += 1;
        }
        let mut value = grid.get(q);
        if c[axis] == cut - 1 {
            q[axis] += 1;
            value |= grid.get(q);
        }
        next.set(c, value);
    }
    let mut slab = dims.map(|n| n + 1);
    slab[axis] = 1;
    let mut change = 0;
    for mut v in Grid::positions(slab) {
        for k in cut - 1..=cut + 1 {
            v[axis] = k;
            change -= euler[grid.mask(v) as usize];
        }
        for k in cut - 1..=cut {
            v[axis] = k;
            let mask = next.mask(v) as usize;
            if bad[mask] {
                return Ok(None);
            }
            change += euler[mask];
        }
    }
    Ok((change == 0).then_some(next))
}

pub(super) fn adapt(voxels: &mut VoxelGrid, factor: usize) -> Result<bool> {
    let mut grid = Grid::new(std::array::from_fn(|i| voxels.planes[i].len() - 1))?;
    for &c in &voxels.occupied {
        grid.set(c, 1);
    }
    let bad = std::array::from_fn(|m| !connected(m as u8) || !connected(!(m as u8)));
    if !regularize(&mut grid, &bad) {
        return Ok(false);
    }
    let euler = std::array::from_fn(|i| euler_term(i as u8));
    let solid: i64 = Grid::positions(grid.dims.map(|n| n + 1))
        .map(|v| i64::from(euler[grid.mask(v) as usize]))
        .sum();
    if i128::from(solid) * 2 != voxels.source_topology.iter().sum::<i128>() {
        return Ok(false);
    }
    for step in [2, 4].into_iter().filter(|&s| s <= factor) {
        for axis in 0..3 {
            let planes = &mut voxels.planes[axis];
            for coordinate in (step / 2..*planes.last().unwrap()).step_by(step) {
                let cut = planes
                    .binary_search(&coordinate)
                    .expect("current refinement plane exists");
                if let Some(next) = remove_plane(&grid, axis, cut, &bad, &euler)? {
                    grid = next;
                    planes.remove(cut);
                }
            }
        }
    }
    voxels.occupied = Grid::positions(grid.dims)
        .filter(|&c| grid.get(c) != 0)
        .collect();
    Ok(check_boundary(
        &voxels.occupied,
        &voxels.source_topology,
        voxels.planes.iter().map(Vec::len).max().unwrap() - 1,
    )
    .is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coarsening_keeps_planes_that_bound_a_thin_tunnel() -> Result<()> {
        let dims = [4, 4, 2];
        let occupied: BTreeSet<_> = Grid::positions(dims).filter(|c| c[..2] != [1, 1]).collect();
        let mut grid = VoxelGrid {
            occupied: occupied.clone(),
            planes: dims.map(|n| (0..=n).collect()),
            width: 1.,
            source_topology: vec![0],
        };
        assert!(adapt(&mut grid, 2)?);
        assert_eq!(grid.planes[2], vec![0, 2]);
        let cell =
            |p: Cell| std::array::from_fn(|i| grid.planes[i].partition_point(|&x| x <= p[i]) - 1);
        assert!(occupied.iter().all(|&p| grid.occupied.contains(&cell(p))));
        assert!(!grid.occupied.contains(&cell([1, 1, 0])));
        Ok(())
    }
}

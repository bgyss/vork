//! HeightField terrain, with episodic stream incision and conservative loose-soil transport.
use anyhow::{Result, ensure};
use glam::DVec3;
use serde_json::json;
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, VecDeque},
};
use vork_scene::libraries::terrain::{Erode, Noise, TerrainOptions};

fn noise(x: f64, z: f64, n: &Noise) -> f64 {
    let (x, z) = (x / n.wavelength, z / n.wavelength);
    let cell = |i: i64, j: i64| {
        let mut h = (i as u64).wrapping_mul(0x9e3779b185ebca87)
            ^ (j as u64).wrapping_mul(0xc2b2ae3d27d4eb4f)
            ^ n.seed;
        h = (h ^ (h >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        h = (h ^ (h >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((h ^ (h >> 31)) >> 40) as f64 / (1u32 << 24) as f64
    };
    let (i, j) = (x.floor() as i64, z.floor() as i64);
    let smooth = |t: f64| t * t * (3. - 2. * t);
    let (u, v) = (smooth(x - x.floor()), smooth(z - z.floor()));
    let row = |j| cell(i, j) * (1. - u) + cell(i.saturating_add(1), j) * u;
    n.amplitude * (2. * ((1. - v) * row(j) + v * row(j.saturating_add(1))) - 1.)
}
struct Bedding {
    origin: Vec<f64>,
    height: Vec<f64>,
    work: Vec<f64>,
    hard: Vec<f64>,
}
impl Bedding {
    fn integral(value: f64, source: &[f64], target: &[f64]) -> f64 {
        let end = source.len() - 1;
        let cycle = (value / source[end]).floor();
        let phase = value - cycle * source[end];
        let i = source
            .partition_point(|&e| e <= phase)
            .saturating_sub(1)
            .min(end - 1);
        cycle * target[end]
            + target[i]
            + (phase - source[i]) / (source[i + 1] - source[i]) * (target[i + 1] - target[i])
    }
    fn lower(&self, i: usize, y: f64, work: f64) -> f64 {
        if work <= 0. {
            return y;
        }
        let w = Self::integral(y - self.origin[i], &self.height, &self.work);
        y.min(self.origin[i] + Self::integral(w - work, &self.work, &self.height))
    }
}
struct Grid {
    rows: usize,
    cols: usize,
    spacing: f64,
}
const DIR: [(isize, isize); 8] = [
    (-1, 0),
    (1, 0),
    (0, -1),
    (0, 1),
    (-1, -1),
    (-1, 1),
    (1, -1),
    (1, 1),
];
impl Grid {
    fn links(&self, i: usize) -> impl Iterator<Item = (usize, usize, f64)> + '_ {
        let (r, c) = (i / self.cols, i % self.cols);
        DIR.into_iter()
            .enumerate()
            .filter_map(move |(d, (dr, dc))| {
                let (rr, cc) = (r.checked_add_signed(dr)?, c.checked_add_signed(dc)?);
                (rr < self.rows && cc < self.cols).then(|| {
                    (
                        d,
                        rr * self.cols + cc,
                        self.spacing * if d < 4 { 1. } else { std::f64::consts::SQRT_2 },
                    )
                })
            })
    }
    fn edge(&self, i: usize) -> bool {
        i < self.cols
            || i >= self.cols * (self.rows - 1)
            || i % self.cols == 0
            || i % self.cols + 1 == self.cols
    }
    fn spill(&self, h: &[f64]) -> Vec<f64> {
        // Sort IEEE doubles as unsigned keys so the smallest outlet floods first.
        let key = |v: f64| {
            let b = v.to_bits();
            if b >> 63 == 0 { b ^ (1 << 63) } else { !b }
        };
        let mut level = h.to_vec();
        let mut seen = vec![false; h.len()];
        let mut heap = BinaryHeap::new();
        let mut inside = VecDeque::new();
        for i in 0..h.len() {
            if self.edge(i) {
                heap.push(Reverse((key(h[i]), i)));
                seen[i] = true;
            }
        }
        while let Some(i) = inside
            .pop_front()
            .or_else(|| heap.pop().map(|Reverse((_, i))| i))
        {
            for dr in -1..=1 {
                for dc in -1..=1 {
                    let (Some(r), Some(c)) = (
                        (i / self.cols).checked_add_signed(dr),
                        (i % self.cols).checked_add_signed(dc),
                    ) else {
                        continue;
                    };
                    if r >= self.rows || c >= self.cols {
                        continue;
                    }
                    let j = r * self.cols + c;
                    if seen[j] {
                        continue;
                    }
                    seen[j] = true;
                    if level[j] <= level[i] {
                        level[j] = level[i] + 0.00001;
                        inside.push_back(j);
                    } else {
                        heap.push(Reverse((key(level[j]), j)));
                    }
                }
            }
        }
        level
    }
}
struct Bake {
    rock: Vec<f64>,
    soil: Vec<f64>,
    flow: Vec<f64>,
    wear: Vec<f64>,
    deposit: Vec<f64>,
}
impl Bake {
    fn surface(&self) -> Vec<f64> {
        self.rock
            .iter()
            .zip(&self.soil)
            .map(|(r, s)| r + s)
            .collect()
    }
    fn incise(&mut self, g: &Grid, storm: f64, beds: Option<&Bedding>) {
        let s = self.surface();
        let level = g.spill(&s);
        let n = s.len();
        let mut order: Vec<_> = (0..n).collect();
        order.sort_unstable_by(|&a, &b| level[b].total_cmp(&level[a]).then(b.cmp(&a)));
        let mut primary: Vec<_> = (0..n).collect();
        let mut distance = vec![g.spacing; n];
        let mut weights = vec![[0.; 8]; n];
        let mut area = vec![g.spacing * g.spacing; n];
        for &i in &order {
            let mut high = 0.;
            let mut sum = 0.;
            for (d, j, dist) in g.links(i) {
                let w = ((level[i] - level[j]) / dist).max(0.).powi(6);
                weights[i][d] = w;
                sum += w;
                if w > high {
                    high = w;
                    primary[i] = j;
                    distance[i] = dist;
                }
            }
            if sum > 0. {
                for (d, j, _) in g.links(i) {
                    weights[i][d] /= sum;
                    area[j] += area[i] * weights[i][d];
                }
            }
        }
        let mut bed = s.clone();
        let mut load = vec![0.; n];
        let mut grade = vec![0.; n];
        for &i in order.iter().rev() {
            let j = primary[i];
            grade[i] = ((s[i] - s[j]) / distance[i]).max(0.);
            if grade[i] < 0.24 {
                continue;
            }
            let response =
                0.75 * storm * (area[i] - 5. * g.spacing.powi(2)).max(0.).sqrt() / distance[i];
            let work = (response / (1. + response) * (s[i] - bed[j] - 0.24 * distance[i]))
                .clamp(0., 14. * storm);
            let loose = self.soil[i].min(work);
            let rock = self.rock[i];
            let lower = beds.map_or(rock - (work - loose), |b| b.lower(i, rock, work - loose));
            self.rock[i] = lower;
            self.soil[i] -= loose;
            self.wear[i] += rock - lower;
            load[i] = loose + (rock - lower);
            bed[i] = s[i] - load[i];
        }
        for i in order {
            if g.edge(i) {
                continue;
            }
            let capacity =
                0.50 * storm * area[i] / g.spacing.powi(2) * grade[i].min(1.6).powf(1.55);
            let retain = if primary[i] == i {
                load[i]
            } else {
                ((load[i] - capacity).max(0.) * ((0.39 - grade[i]) / 0.28).clamp(0., 1.))
                    .min(3. * storm)
            };
            self.soil[i] += retain;
            self.deposit[i] += retain;
            for (d, j, _) in g.links(i) {
                load[j] += (load[i] - retain) * weights[i][d];
            }
        }
    }
    fn erode(&mut self, g: &Grid, o: &Erode, beds: Option<&Bedding>) {
        let n = self.rock.len();
        let mut water = vec![0.; n];
        let mut sediment = vec![0.; n];
        let slope = o.repose.tan();
        for step in 0..o.steps {
            if step % 21 == 0 && o.rain > 0. {
                self.incise(
                    g,
                    21.min(o.steps - step) as f64 * o.rain / (21. * 0.29),
                    beds,
                );
            }
            for w in &mut water {
                *w += o.rain;
            }
            let head: Vec<_> = self
                .surface()
                .iter()
                .zip(&water)
                .map(|(h, w)| h + w)
                .collect();
            let mut next_water = water.clone();
            let mut next_sed = sediment.clone();
            for i in 0..n {
                let mut flux = [0.; 8];
                let mut potential = if g.edge(i) { 0.5 * water[i] } else { 0. };
                let mut grade = 0.;
                for (d, j, dist) in g.links(i) {
                    let drop = (head[i] - head[j]).max(0.);
                    grade += drop / dist;
                    flux[d] = (water[i] * drop / dist).min(0.09 * drop);
                    potential += flux[d];
                }
                let share = if potential > 0. {
                    (0.7 * water[i] / potential).min(1.)
                } else {
                    1.
                };
                let outgoing = share * potential;
                let excess = sediment[i] - 0.16 * outgoing * grade.min(2.);
                let deposit = excess.max(0.) * 0.24;
                let entrain = ((-excess).max(0.) * 0.22).min(0.5);
                let loose = self.soil[i].min(entrain);
                let work = (entrain - loose) * 0.35;
                let rock = beds.map_or(work, |b| self.rock[i] - b.lower(i, self.rock[i], work));
                self.rock[i] -= rock;
                self.soil[i] += deposit - loose;
                self.wear[i] += rock;
                self.deposit[i] += deposit;
                self.flow[i] += outgoing;
                let change = loose + rock - deposit;
                let concentration = if water[i] > 0. {
                    (sediment[i] + change) / water[i]
                } else {
                    0.
                };
                next_water[i] -= outgoing;
                next_sed[i] += change - outgoing * concentration;
                for (d, j, _) in g.links(i) {
                    let f = share * flux[d];
                    next_water[j] += f;
                    next_sed[j] += f * concentration;
                }
            }
            water = next_water;
            for w in &mut water {
                *w *= 0.94;
            }
            sediment = next_sed;
            let h = self.surface();
            let mut next = self.soil.clone();
            for i in 0..n {
                let mut transfer = [0.; 8];
                let mut total = 0.;
                for (d, j, dist) in g.links(i) {
                    transfer[d] = 0.12 * (h[i] - h[j] - slope * dist).max(0.);
                    total += transfer[d];
                }
                if total > 0. {
                    let limit = (self.soil[i] / total).min(1.);
                    next[i] -= limit * total;
                    for (d, j, _) in g.links(i) {
                        next[j] += limit * transfer[d];
                    }
                }
            }
            self.soil = next;
        }
        for (i, s) in sediment.into_iter().enumerate() {
            self.soil[i] += s;
            self.deposit[i] += s;
        }
    }
}

pub fn evaluate(argument: &str) -> Result<String> {
    let o: TerrainOptions = serde_json::from_str(argument)?;
    ensure!(
        !o.name.trim().is_empty() && !o.name.contains(['.', '/']),
        "supply a name without . or /"
    );
    let rows = o.height.len();
    let cols = o.height.first().map_or(0, Vec::len);
    ensure!(
        rows >= 2 && cols >= 2 && o.height.iter().all(|r| r.len() == cols) && o.spacing > 0.,
        "height requires a rectangular grid of at least 2 by 2 and positive spacing"
    );
    for n in o
        .noise
        .iter()
        .chain(o.strata.iter().flat_map(|s| s.warp.iter()))
    {
        ensure!(n.wavelength > 0., "noise wavelength must be positive");
    }
    let g = Grid {
        rows,
        cols,
        spacing: o.spacing,
    };
    let xy = |i: usize| {
        (
            o.origin[0] + (i % cols) as f64 * g.spacing,
            o.origin[1] + (i / cols) as f64 * g.spacing,
        )
    };
    let h: Vec<_> = o
        .height
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, y)| {
            let (x, z) = xy(i);
            y + o.noise.as_ref().map_or(0., |n| noise(x, z, n))
        })
        .collect();
    let n = h.len();
    let beds = if let Some(s) = o.strata {
        ensure!(!s.beds.is_empty(), "strata needs at least one bed");
        let mut b = Bedding {
            origin: (0..n)
                .map(|i| {
                    let (x, z) = xy(i);
                    s.datum
                        + s.dip[0] * x
                        + s.dip[1] * z
                        + s.warp.as_ref().map_or(0., |w| noise(x, z, w))
                })
                .collect(),
            height: vec![0.],
            work: vec![0.],
            hard: vec![0.],
        };
        for layer in s.beds {
            ensure!(
                layer.thickness > 0. && layer.erodibility > 0.,
                "bed thickness and erodibility must be positive"
            );
            b.height.push(b.height.last().unwrap() + layer.thickness);
            b.work
                .push(b.work.last().unwrap() + layer.thickness / layer.erodibility);
            b.hard.push(
                b.hard.last().unwrap()
                    + if layer.erodibility < 1. {
                        layer.thickness
                    } else {
                        0.
                    },
            );
        }
        Some(b)
    } else {
        None
    };
    let mut b = Bake {
        rock: h.iter().map(|y| y - 4.).collect(),
        soil: vec![4.; n],
        flow: vec![0.; n],
        wear: vec![0.; n],
        deposit: vec![0.; n],
    };
    if let Some(e) = o.erode {
        ensure!(
            e.rain >= 0. && e.repose > 0. && e.repose < std::f64::consts::FRAC_PI_2,
            "use nonnegative rain and repose in (0, pi/2)"
        );
        b.erode(&g, &e, beds.as_ref());
    }
    let y = b.surface();
    let geometry = format!("{}_mesh", o.name);
    let mut buffers = json!({});
    let mut attributes = json!({});
    let mut column = |semantic: &str, kind: &str, data: serde_json::Value| {
        let key = format!("{geometry}_{semantic}");
        buffers[&key] = json!({"type":kind,"data":data});
        attributes[semantic] = key.into();
    };
    let mut positions = Vec::with_capacity(n);
    let mut normals = Vec::with_capacity(n);
    let mut indices = Vec::new();
    for i in 0..n {
        let (x, z) = xy(i);
        positions.push([x, y[i], z]);
        let (r, c) = (i / cols, i % cols);
        let (l, rgt) = (c.saturating_sub(1), (c + 1).min(cols - 1));
        let (up, down) = (r.saturating_sub(1), (r + 1).min(rows - 1));
        let dx = (y[r * cols + rgt] - y[r * cols + l]) / ((rgt - l) as f64 * g.spacing);
        let dz = (y[down * cols + c] - y[up * cols + c]) / ((down - up) as f64 * g.spacing);
        normals.push(DVec3::new(-dx, 1., -dz).normalize());
        if c + 1 < cols && r + 1 < rows {
            indices.extend([i, i + cols, i + 1, i + 1, i + cols, i + cols + 1]);
        }
    }
    column("POSITION", "vec3", json!(positions));
    column("NORMAL", "vec3", json!(normals));
    for (semantic, data) in [
        ("_SOIL", &b.soil),
        ("_FLOW", &b.flow),
        ("_WEAR", &b.wear),
        ("_DEPOSITION", &b.deposit),
    ] {
        column(semantic, "f32", json!(data));
    }
    if let Some(beds) = beds {
        let hard: Vec<_> = (0..n)
            .map(|i| {
                (Bedding::integral(h[i] - 4. - beds.origin[i], &beds.height, &beds.hard)
                    - Bedding::integral(b.rock[i] - beds.origin[i], &beds.height, &beds.hard))
                .max(0.)
            })
            .collect();
        column("_HARD_WEAR", "f32", json!(hard));
    }
    for (name, range) in [
        ("_HEIGHT_MASK", o.height_mask),
        ("_SLOPE_MASK", o.slope_mask),
    ] {
        if let Some([low, high]) = range {
            ensure!(low != high, "mask endpoints must differ");
            let slope = name == "_SLOPE_MASK";
            ensure!(
                !slope
                    || [low, high]
                        .iter()
                        .all(|v| (0. ..=std::f64::consts::FRAC_PI_2).contains(v)),
                "slope_mask angles must lie in [0, pi/2]"
            );
            let mask: Vec<_> = (0..n)
                .map(|i| {
                    let value = if slope { normals[i].y.acos() } else { y[i] };
                    let t = ((value - low) / (high - low)).clamp(0., 1.);
                    t * t * (3. - 2. * t)
                })
                .collect();
            column(name, "f32", json!(mask));
        }
    }
    let index = format!("{geometry}_indices");
    buffers[&index] = json!({"type":"u32","data":indices});
    Ok(json!({"geometry":{(&geometry):{"attributes":attributes,"indices":index}},"buffers":buffers,"nodes":[{"type":"mesh","name":geometry,"geometry":geometry}]}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wet_layered_ridge_matches_reference_fields() -> Result<()> {
        // #3679's NumPy bake, sampled at the lip and integrated over the ridge.
        let height: Vec<Vec<f64>> = (0i32..9)
            .map(|z| {
                (0..12)
                    .map(|x| {
                        8. + x as f64 * 0.83
                            + if x > 4 {
                                (8 - (z - 4).abs() * 3).max(0) as f64
                            } else {
                                0.
                            }
                    })
                    .collect()
            })
            .collect();
        let options = json!({"height":height,"spacing":1.2,"name":"ridge",
            "erode":{"rain":0.43,"steps":42},
            "strata":{"beds":[{"thickness":0.75,"erodibility":0.12},{"thickness":1.4,"erodibility":1.8}],
                "datum":0.23,"dip":[0.12,-0.1]}});
        let mesh: serde_json::Value = serde_json::from_str(&evaluate(&options.to_string())?)?;
        for (field, lip, sum) in [
            ("_FLOW", 21.23705710, 2611.13875860),
            ("_WEAR", 0.04699126, 1.62871778),
            ("_DEPOSITION", 0.02365803, 10.59331829),
            ("_HARD_WEAR", 0.04699126, 0.11726589),
        ] {
            let column: Vec<f64> = serde_json::from_value(
                mesh["buffers"][format!("ridge_mesh_{field}")]["data"].clone(),
            )?;
            assert!((column[4 * 12 + 5] - lip).abs() < 1e-6, "{field} at lip");
            assert!(
                (column.iter().sum::<f64>() - sum).abs() < 1e-5,
                "{field} sum"
            );
        }
        Ok(())
    }
}

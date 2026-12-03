//! Test-only nonzero scanline rasteriser: turns outlines into coverage masks
//! for the path geometry tests.

use crate::blend::BlendPathPoint;
use crate::path_geom::vec2::{v2, Cubic, V2};

/// Flatten path points (move/line/curve) into closed polygons.
pub fn polygons(points: &[BlendPathPoint]) -> Vec<Vec<V2>> {
    let mut out: Vec<Vec<V2>> = Vec::new();
    let mut cur = V2::default();
    for p in points {
        match p {
            BlendPathPoint::Move { x, y } => {
                cur = v2(*x, *y);
                out.push(vec![cur]);
            }
            BlendPathPoint::Line { x, y } => {
                cur = v2(*x, *y);
                if let Some(poly) = out.last_mut() {
                    poly.push(cur);
                }
            }
            BlendPathPoint::Curve { x, y, cp1, cp2 } => {
                let c = Cubic([cur, v2(cp1.0, cp1.1), v2(cp2.0, cp2.1), v2(*x, *y)]);
                if let Some(poly) = out.last_mut() {
                    for i in 1..=16 {
                        poly.push(c.eval(i as f64 / 16.0));
                    }
                }
                cur = v2(*x, *y);
            }
            _ => panic!("outline emits only move/line/curve"),
        }
    }
    out
}

/// A coverage grid over `[x0, x0 + w·px) × [y0, y0 + h·px)`, sampled at pixel
/// centres.
#[derive(Clone)]
pub struct Grid {
    pub x0: f64,
    pub y0: f64,
    pub px: f64,
    pub w: usize,
    pub h: usize,
}

impl Grid {
    pub fn around(minx: f64, miny: f64, maxx: f64, maxy: f64, px: f64, margin: f64) -> Grid {
        let x0 = minx - margin;
        let y0 = miny - margin;
        Grid {
            x0,
            y0,
            px,
            w: (((maxx + margin - x0) / px).ceil() as usize).max(1),
            h: (((maxy + margin - y0) / px).ceil() as usize).max(1),
        }
    }

    /// Nonzero winding coverage of `polys`, each implicitly closed.
    pub fn fill_nonzero(&self, polys: &[Vec<V2>]) -> Vec<bool> {
        let mut out = vec![false; self.w * self.h];
        let mut xs: Vec<(f64, i32)> = Vec::new();
        for row in 0..self.h {
            let y = self.y0 + (row as f64 + 0.5) * self.px;
            xs.clear();
            for poly in polys {
                let n = poly.len();
                for i in 0..n {
                    let (a, b) = (poly[i], poly[(i + 1) % n]);
                    if (a.y <= y) != (b.y <= y) {
                        let x = a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x);
                        xs.push((x, if b.y > a.y { 1 } else { -1 }));
                    }
                }
            }
            xs.sort_by(|p, q| p.0.partial_cmp(&q.0).unwrap_or(std::cmp::Ordering::Equal));
            let mut wind = 0;
            for k in 0..xs.len() {
                wind += xs[k].1;
                if wind != 0 && k + 1 < xs.len() {
                    let (xa, xb) = (xs[k].0, xs[k + 1].0);
                    let c0 = (((xa - self.x0) / self.px) - 0.5).ceil().max(0.0) as usize;
                    let c1 = (((xb - self.x0) / self.px) - 0.5).floor();
                    if c1 < 0.0 {
                        continue;
                    }
                    let c1 = (c1 as usize).min(self.w - 1);
                    for c in c0..=c1 {
                        out[row * self.w + c] = true;
                    }
                }
            }
        }
        out
    }
}

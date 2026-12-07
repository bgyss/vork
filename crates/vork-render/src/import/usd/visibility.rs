//! Held USD visibility on a scale node, separate from the authored transform.
use super::*;
use crate::import::geometry::Geometry;

#[derive(Clone)]
pub(super) struct Visibility {
    pub start: bool,
    // Sorted changes in clip seconds. The first key covers time zero.
    keys: Vec<([f32; 1], bool)>,
}

impl Visibility {
    pub fn inherited_default() -> Self {
        Self {
            start: true,
            keys: Vec::new(),
        }
    }

    pub fn at_start(stage: &Stage, prim: usize) -> Self {
        Self {
            start: visible(stage, prim),
            keys: Vec::new(),
        }
    }

    pub fn read(stage: &Stage, prim: usize, start: f64, rate: f64, animate: bool) -> Result<Self> {
        let mut result = Self::at_start(stage, prim);
        if animate && stage.authored(prim, c"visibility") {
            let times = motion::samples(stage.time_samples(prim, Some(c"visibility"))?);
            let seconds = motion::seconds(&times, rate)?;
            for (time, second) in times.into_iter().zip(seconds) {
                stage.set_time(time);
                result.push(second, visible(stage, prim));
            }
            stage.set_time(start);
        }
        Ok(result)
    }

    fn push(&mut self, time: [f32; 1], value: bool) {
        if self.keys.last().is_none_or(|key| key.1 != value) {
            if self.keys.is_empty() && time[0] > 0. {
                self.keys.push(([0.], value));
            } else {
                self.keys.push((time, value));
            }
        }
    }

    pub fn drawable(&self) -> bool {
        self.start || self.keys.iter().any(|key| key.1)
    }

    pub fn constant(&self) -> Option<bool> {
        self.keys.is_empty().then_some(self.start)
    }

    pub fn inherited(&self, parent: &Self) -> Self {
        // A reset xform reattaches the node outside the parent transform.
        // Merge both held tracks so that the reattachment keeps USD pruning.
        let mut result = Self {
            start: self.start && parent.start,
            keys: Vec::new(),
        };
        let mut a = self.keys.iter().peekable();
        let mut b = parent.keys.iter().peekable();
        let mut va = a.peek().map_or(self.start, |key| key.1);
        let mut vb = b.peek().map_or(parent.start, |key| key.1);
        while a.peek().is_some() || b.peek().is_some() {
            let t = a
                .peek()
                .map_or(f32::INFINITY, |key| key.0[0])
                .min(b.peek().map_or(f32::INFINITY, |key| key.0[0]));
            if a.peek().is_some_and(|key| key.0[0] == t) {
                va = a.next().unwrap().1;
            }
            if b.peek().is_some_and(|key| key.0[0] == t) {
                vb = b.next().unwrap().1;
            }
            result.push([t], va && vb);
        }
        result
    }

    pub fn track(&self, geometry: &mut Geometry) -> Option<motion::Track> {
        if !self.drawable() || self.keys.iter().all(|key| key.1 == self.start) {
            return None;
        }
        let (times, scales): (Vec<_>, Vec<_>) = self
            .keys
            .iter()
            .map(|&(time, visible)| (time, [f32::from(visible); 3]))
            .unzip();
        Some(motion::Track::new(geometry, &times, &scales, "VEC3", "scale").held())
    }
}

fn visible(stage: &Stage, prim: usize) -> bool {
    stage.token(prim, c"visibility").as_deref() != Some("invisible")
}

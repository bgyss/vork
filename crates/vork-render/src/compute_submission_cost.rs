use crate::constants;

#[derive(Default)]
pub(super) struct SubmissionCost {
    // Count each distinct kind once for attribution when the pair retires.
    pub(super) kinds: Vec<usize>,
    counts: Vec<usize>,
    pub(super) estimated_ms: f64,
}

impl SubmissionCost {
    pub(super) fn admit(&mut self, kind: usize, estimate: Option<f64>) -> bool {
        let ms = estimate
            .filter(|ms| ms.is_finite() && *ms > 0.)
            .unwrap_or(f64::INFINITY);
        if (self.estimated_ms > 0. || !self.kinds.is_empty())
            && self.estimated_ms + ms > constants::SAMPLE_GROUP_GPU_MS / 4.
        {
            return false;
        }
        self.estimated_ms += ms;
        if kind >= self.counts.len() {
            self.counts.resize(kind + 1, 0);
        }
        if self.counts[kind] == 0 {
            self.kinds.push(kind);
        }
        self.counts[kind] += 1;
        true
    }

    pub(super) fn retire(&self, estimates: &mut Vec<Option<f64>>, duration: Option<f64>) {
        let duration = duration.filter(|ms| ms.is_finite() && *ms > 0.);
        for &kind in &self.kinds {
            estimates.resize(estimates.len().max(kind + 1), None);
            let previous = estimates[kind];
            estimates[kind] = duration.map(|ms| {
                let count = self.counts[kind] as f64;
                let unit = ms / count;
                match previous {
                    Some(old) if self.kinds.len() > 1 => {
                        let excess = (ms - self.estimated_ms).max(0.);
                        old.max((old + excess / count).min(unit))
                    }
                    Some(old) if old > unit => old * 0.875 + unit * 0.125,
                    _ => unit,
                }
            });
        }
    }

    pub(super) fn clear(&mut self) {
        for kind in self.kinds.drain(..) {
            self.counts[kind] = 0;
        }
        self.estimated_ms = 0.;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_feedback_keeps_every_repetition_isolated() {
        let mut batch = SubmissionCost::default();
        for _ in 0..64 {
            assert!(batch.admit(0, None));
            assert!(!batch.admit(0, None));
            assert!(!batch.admit(1, Some(0.01)));
            batch.clear();
        }
    }

    #[test]
    fn mixed_prefix_uses_total_and_only_homogeneous_evidence_lowers_estimates() {
        let mut batch = SubmissionCost::default();
        let mut units = vec![Some(40.), Some(11.)];
        for kind in [0, 1, 1] {
            assert!(batch.admit(kind, units[kind]));
        }
        assert!(!batch.admit(1, units[1]));
        batch.retire(&mut units, Some(31.));
        assert_eq!(units, [Some(40.), Some(11.)]);
        batch.retire(&mut units, Some(82.));
        assert_eq!(units, [Some(60.), Some(21.)]);
        batch.clear();
        assert!(batch.admit(1, units[1]));
        batch.retire(&mut units, Some(13.));
        assert_eq!(units[1], Some(20.));
        batch.retire(&mut units, None);
        assert_eq!(units, [Some(60.), None]);
    }
}

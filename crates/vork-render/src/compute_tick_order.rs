//! Sampling ranges and repeat counts in authored simulation step order.
use std::ops::Range;
use vork_scene::v2::{RepeatUntil, SimulationRepeat};

pub(super) use vork_scene::libraries::simulation::Sample;
pub(super) struct Runs {
    pub control: Option<String>,
    pub ranges: Vec<(Sample, Range<usize>, Vec<usize>)>,
    pub iterations: u64,
}

pub(super) fn plan<'a>(
    steps: &[String],
    repeats: &'a [SimulationRepeat],
    endpoint: impl Fn(&str) -> Sample,
    reserve: impl Fn(&str) -> Vec<usize>,
) -> Vec<(Runs, Option<&'a RepeatUntil>)> {
    let mut sections = Vec::new();
    let mut section = |range: Range<usize>, iterations, until, control| {
        let mut ranges: Vec<(Sample, Range<usize>, Vec<usize>)> = Vec::new();
        for step in range {
            let right = endpoint(&steps[step]);
            let reservation = reserve(&steps[step]);
            if let Some((_, run, end_reservation)) = ranges.last_mut().filter(|(previous, _, end)| *previous == right && end.is_empty()) {
                run.end = step + 1;
                *end_reservation = reservation;
            } else {
                ranges.push((right, step..step + 1, reservation));
            }
        }
        if !ranges.is_empty() {
            sections.push((Runs { ranges, iterations, control }, until));
        }
    };
    let mut start = 0;
    for block in repeats {
        section(start..block.start, 1, None, None);
        section(
            block.start..block.end,
            block.iterations,
            block.until.as_ref().filter(|_| block.iterations > 1),
            block.substeps.clone(),
        );
        start = block.end;
    }
    section(start..steps.len(), 1, None, None);
    sections
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_fences_precede_fill_in_each_sweep() {
        let steps = ["count", "offsets", "fill", "solve"].map(str::to_owned);
        let sections = plan(&steps, &[], |_| Sample::Start, |s| if s == "offsets" { vec![2, 3] } else { vec![] });
        assert_eq!(sections[0].0.ranges, [(Sample::Start, 0..2, vec![2, 3]), (Sample::Start, 2..4, vec![])]);
    }

    #[test]
    fn fixed_repeats_keep_endpoint_order_without_expanding_sweeps() {
        let steps = ["setup", "write", "sample", "advance", "end"].map(str::to_owned);
        let repeats = [SimulationRepeat {
            start: 1,
            end: 4,
            iterations: 32,
            grow: None,
            substeps: None,
            until: None,
        }];
        let sections = plan(&steps, &repeats, |step| if step == "sample" { Sample::End } else { Sample::Start }, |_| vec![]);
        assert_eq!(sections.len(), 3);
        assert_eq!(sections[0].0.ranges, [(Sample::Start, 0..1, vec![])]);
        assert_eq!(
            sections[1].0.ranges,
            [(Sample::Start, 1..2, vec![]), (Sample::End, 2..3, vec![]), (Sample::Start, 3..4, vec![])]
        );
        assert_eq!(sections[1].0.iterations, 32);
        assert_eq!(sections[2].0.ranges, [(Sample::Start, 4..5, vec![])]);
        assert!(sections.iter().all(|(_, stop)| stop.is_none()));
    }
}

use super::*;
use vork_usd::Placement;

pub(super) struct Keys {
    pub times: Vec<[f32; 1]>,
    pub placements: Vec<Vec<Placement>>,
}

/// USD indexes placements by array position and supplies IDs for masking.
/// Only a stable correspondence can use interpolated render-instance tracks.
pub(super) fn keys(
    stage: &Stage,
    prim: usize,
    start: f64,
    rate: f64,
    base: &[Placement],
    sample_budget: usize,
) -> Result<Option<Keys>> {
    let mut times = Vec::new();
    for field in [
        c"positions",
        c"orientations",
        c"orientationsf",
        c"scales",
        c"protoIndices",
        c"ids",
        c"invisibleIds",
        c"velocities",
        c"accelerations",
        c"angularVelocities",
    ] {
        times.extend(stage.time_samples(prim, Some(field))?);
    }
    times.sort_by(f64::total_cmp);
    times.dedup();
    let times = motion::samples(times);
    if times.is_empty() {
        return Ok(None);
    }
    ensure!(
        base.len().saturating_mul(times.len()) <= sample_budget,
        "placement sampling budget exceeded"
    );
    let placements = (|| {
        let mut samples = Vec::new();
        for &time in &times {
            stage.set_time(time);
            ensure!(
                stage.placement_count(prim)? == base.len(),
                "point membership changes"
            );
            if base.is_empty() {
                continue;
            }
            let key = stage.placements(prim)?;
            ensure!(
                key.iter()
                    .zip(base)
                    .all(|(k, b)| { (k.id, k.prototype) == (b.id, b.prototype) }),
                "point IDs or prototype assignments change"
            );
            samples.push(key);
        }
        Ok(samples)
    })();
    stage.set_time(start);
    let placements = placements?;
    if placements.is_empty() {
        return Ok(None);
    }
    Ok(Some(Keys {
        times: motion::seconds(&times, rate)?,
        placements,
    }))
}

//! Compiler-certified complete-expression extinction bounds. No GPU probes.
use super::*;

/// A refusal names the declared bound that replaces the proof, then why the proof stopped.
#[allow(clippy::too_many_arguments)]
pub(crate) fn certify(
    material: &str,
    shader: &str,
    program: &MediumProgram,
    words: &[Option<u32>],
    ranges: &std::collections::BTreeMap<usize, vork_slang::MediumInputRange>,
    bounds: (Vec3, Vec3),
    world: Option<(Vec3, Vec3)>,
    times: [f32; 2],
) -> Result<f32> {
    program.carrier_extinction_majorant_with_inputs(&programs::abi(),words,ranges,
        std::array::from_fn(|i|[bounds.0[i],bounds.1[i]]),world.map(|(lo,hi)| std::array::from_fn(|i|[lo[i],hi[i]])),times)
        .with_context(|| if world.is_none() { "carrier has no certified world-space extent over its motion" } else { "finite carrier domain" })
        .with_context(|| refusal(material, shader))
}

pub(crate) fn refusal(material: &str, shader: &str) -> String {
    format!("medium shader {shader:?}: vork cannot prove an upper bound on its extinction; \
        declare one with material.extinction_majorant on material {material:?}, at least the largest absorption + scattering per world metre \
        (any channel) the shader returns inside its carrier, for example \
        {material:?}: {{\"program\": {shader:?}, \"extinction_majorant\": 1.0, \"inputs\": {{...}}}}; \
        frames where the shader exceeds it are refused (vork help fog). The proof stopped at")
}

/// A proven majorant this many times the sampled extinction costs path
/// tracing about as many wasted steps through the medium: warn.
const LOOSE_FACTOR: f32 = 100.;

/// Compare a proven majorant with the extinction sampled inside its domain.
#[allow(clippy::too_many_arguments)]
pub(crate) fn warn_if_loose(
    material: &str,
    shader: &str,
    program: &MediumProgram,
    words: &[Option<u32>],
    ranges: &std::collections::BTreeMap<usize, vork_slang::MediumInputRange>,
    bounds: (Vec3, Vec3),
    world: Option<(Vec3, Vec3)>,
    times: [f32; 2],
    majorant: f32,
    cells: Option<&[u32]>,
) {
    let Ok(samples) = program.extinction_samples(&programs::abi(), words, ranges,
        std::array::from_fn(|i| [bounds.0[i], bounds.1[i]]), world.map(|(lo, hi)| std::array::from_fn(|i| [lo[i], hi[i]])), times)
    else { return };
    let mut peaks = std::collections::BTreeMap::<usize, (f32, f32)>::new();
    for (local, world, sample) in samples {
        let (cell, ceiling) = cells.map_or((0, majorant), |table| cell_bound(table, local, world, majorant));
        let (_, peak) = peaks.entry(cell).or_insert((ceiling, 0.));
        *peak = peak.max(sample);
    }
    let worst = peaks.into_iter().filter(|(_, (bound, peak))| *peak > 0. && *bound > LOOSE_FACTOR * *peak)
        .max_by(|(_, (a, p)), (_, (b, q))| (a / p).total_cmp(&(b / q)));
    if let Some((cell, (bound, peak))) = worst {
        let message = if cells.is_some() {
            use vork_slang::progress::significant;
            format!("medium shader {shader:?} on material {material:?}: tracking cell {cell} has a certified extinction bound of {} per world metre, {}x the largest extinction sampled in that cell ({}). This cell can incur extra null collisions.",
                significant(bound), significant(bound / peak), significant(peak))
        } else { loose(material, shader, bound, peak) };
        warnings::dropped_once("medium_majorant_loose",
            serde_json::json!({"material": material, "program": shader, "majorant": bound, "sampled_peak": peak}),
            message);
    }
}

fn cell_bound(table: &[u32], local: [f32; 3], world: Option<[f32; 3]>, global: f32) -> (usize, f32) {
    use vork_slang::registry::{SPATIAL_CELLS, SPATIAL_DATA, SPATIAL_DIMS, SPATIAL_HIGH, SPATIAL_KIND, SPATIAL_KNOT_WORDS, SPATIAL_LOW};
    let (cell, index) = if table[SPATIAL_KIND] == 2 {
        let radius = Vec3::from_array(local).as_dvec3().length();
        let shells = &table[SPATIAL_DATA..];
        let cell = (0..SPATIAL_CELLS).rfind(|i| f64::from(f32::from_bits(shells[SPATIAL_KNOT_WORDS*i])) <= radius).unwrap_or(0);
        (cell, SPATIAL_DATA + SPATIAL_KNOT_WORDS*cell + 1)
    } else {
        let point = if table[SPATIAL_KIND] == 3 { world.unwrap() } else { local };
        let xyz: [usize; 3] = std::array::from_fn(|axis| {
            let lo = f32::from_bits(table[SPATIAL_LOW + axis]);
            let hi = f32::from_bits(table[SPATIAL_HIGH + axis]);
            let dim = table[SPATIAL_DIMS + axis] as usize;
            (((point[axis] - lo) / (hi - lo) * dim as f32) as usize).min(dim - 1)
        });
        let cell = xyz[0] + table[SPATIAL_DIMS] as usize * (xyz[1] + table[SPATIAL_DIMS + 1] as usize * xyz[2]);
        (cell, SPATIAL_DATA + cell)
    };
    (cell, global.min(f32::from_bits(table[index])))
}

pub(crate) fn loose(material: &str, shader: &str, majorant: f32, peak: f32) -> String {
    use vork_slang::progress::significant;
    format!("medium shader {shader:?} on material {material:?}: vork proved an extinction bound of {} per world metre, \
        {}x the largest extinction sampled inside its carrier ({}). This bound can incur extra null collisions. \
        A smaller material.extinction_majorant requires a bound on extinction throughout the carrier and shutter (vork help fog).",
        significant(majorant), significant(majorant / peak), significant(peak))
}

/// Include every render view's shutter, including captured render images.
pub(crate) fn certification_times(scene:&v2::Scene)->[f32;2] {
    std::iter::once(scene.render.clone())
        .chain(scene.images.values().filter_map(|image|image.resolved_render(&scene.render)))
        .map(|render| {
            let shutter=render.motion_blur.as_ref().map_or(0.,|m|m.shutter/render.fps.as_f32());
            let offset=render.motion_blur.as_ref().map_or(0.,|m|m.position.offset());
            [(offset-0.5)*shutter,render.duration.as_f32()+(offset+0.5)*shutter]
        }).fold([0.,0.],|[a,b],[c,d]|[a.min(c),b.max(d)])
}

#[cfg(test)]
mod refusal_tests {
    #[test]
    fn warning_uses_the_sampled_cell_ceiling() {
        use vork_slang::registry::{SPATIAL_DATA, SPATIAL_DIMS, SPATIAL_KIND, SPATIAL_LOW, SPATIAL_TABLE_WORDS};
        let mut table = vec![0; SPATIAL_TABLE_WORDS];
        crate::medium::init_dense(&mut table);
        table[SPATIAL_DIMS..SPATIAL_LOW].copy_from_slice(&[2, 1, 1]);
        table[SPATIAL_DATA..SPATIAL_DATA + 2].copy_from_slice(&[0.001f32.to_bits(), 200f32.to_bits()]);
        assert_eq!(super::cell_bound(&table, [-0.5, 0., 0.], None, 100.), (0, 0.001));
        assert_eq!(super::cell_bound(&table, [0.5, 0., 0.], None, 100.), (1, 100.));
        table[SPATIAL_KIND] = 3;
        assert_eq!(super::cell_bound(&table, [0.5, 0., 0.], Some([-0.5, 0., 0.]), 100.), (0, 0.001));
    }

    #[test]
    fn loose_bound_warning_distinguishes_the_bound_from_samples() {
        let text = super::loose("ink", "ink", 1.8e8, 380.);
        assert_eq!(text, r#"medium shader "ink" on material "ink": vork proved an extinction bound of 1.80e8 per world metre, 474000x the largest extinction sampled inside its carrier (380). This bound can incur extra null collisions. A smaller material.extinction_majorant requires a bound on extinction throughout the carrier and shutter (vork help fog)."#);
    }
    #[test]
    fn refusal_names_the_declared_bound_with_an_example() {
        let text = super::refusal("shaft", "shaft_dust");
        assert_eq!(text, r#"medium shader "shaft_dust": vork cannot prove an upper bound on its extinction; declare one with material.extinction_majorant on material "shaft", at least the largest absorption + scattering per world metre (any channel) the shader returns inside its carrier, for example "shaft": {"program": "shaft_dust", "extinction_majorant": 1.0, "inputs": {...}}; frames where the shader exceeds it are refused (vork help fog). The proof stopped at"#);
    }
}

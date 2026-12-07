//! Run the shipped fine erosion stages on the host, one stencil at a time.
use super::{Bake, Bedding, Grid};
use anyhow::{Result, ensure};
use vork_scene::libraries::terrain::Erode;

unsafe extern "C" {
    fn vork_terrain_host(
        columns: u32,
        rows: u32,
        steps: usize,
        rain: f32,
        spacing: f32,
        repose: f32,
        ground: *mut [f32; 4],
        fluid: *mut [f32; 4],
        pipes: *mut [f32; 4],
        scratch: *mut [f32; 4],
        slide: *mut [f32; 4],
        reference: *mut [f64; 2],
        beds: *mut [f64; 2],
        layers: u32,
        wet: bool,
    );
}

pub(super) fn run(
    bake: &mut Bake,
    grid: &Grid,
    storm: &Erode,
    beds: Option<&Bedding>,
) -> Result<()> {
    let cells = bake.rock.len();
    ensure!(
        cells == grid.cols * grid.rows && cells <= u32::MAX as usize,
        "terrain grid exceeds the fine erosion index range"
    );
    let mut layers = beds.map_or_else(
        || vec![[0.; 2]],
        |beds| {
            beds.height
                .iter()
                .zip(&beds.work)
                .map(|(&h, &w)| [h, w])
                .collect()
        },
    );
    let mut reference = bake.fine_reference(beds).collect::<Vec<_>>();
    let mut ground = bake.fine_ground();
    let wet = storm.rain > 0.;
    let water_cells = if wet { cells } else { 0 };
    let mut fluid = vec![[0.; 4]; water_cells];
    let mut pipes = vec![[0.; 4]; water_cells];
    let mut scratch = vec![[0.; 4]; cells];
    let mut slide = vec![[0.; 4]; cells];
    // Each stage visits only cells in the grid. Dry runs invoke only the two
    // stages that do not access fluid or pipes. All buffers live for the call.
    unsafe {
        vork_terrain_host(
            grid.cols as u32,
            grid.rows as u32,
            storm.steps,
            0.75 * storm.rain as f32,
            grid.spacing as f32,
            storm.repose.tan() as f32,
            ground.as_mut_ptr(),
            fluid.as_mut_ptr(),
            pipes.as_mut_ptr(),
            scratch.as_mut_ptr(),
            slide.as_mut_ptr(),
            reference.as_mut_ptr(),
            layers.as_mut_ptr(),
            u32::try_from(layers.len() - 1)?,
            wet,
        );
    }
    for (i, ground) in ground.into_iter().enumerate() {
        bake.finish_ground(i, ground);
        bake.finish_fluid(i, fluid.get(i).copied().unwrap_or_default());
        bake.exported += slide[i][3] as f64;
    }
    Ok(())
}

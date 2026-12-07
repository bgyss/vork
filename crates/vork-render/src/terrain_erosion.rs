//! The terrain builder uses the same device admission and shipped compute pipelines as rendering.
use super::*;
use vork_scene::libraries::terrain::Erode;
use vork_std::terrain::{Bake, Bedding, Grid, Terrain};
use wgpu::{self as w, util::DeviceExt};

pub fn bake_terrain(argument: &str) -> Result<String> {
    ErosionDevice::new(None, DeviceNeeds::default(), Default::default())
        .bake(Terrain::parse(argument)?)
}

/// A render keeps the device admitted during terrain expansion, and a
/// session can supply its existing renderer.
pub(crate) struct ErosionDevice<'a> {
    held: Option<&'a Renderer>,
    opened: std::cell::OnceCell<Option<Renderer>>,
    needs: DeviceNeeds,
    loss: failure::SessionLoss,
}

enum Executor<'a> {
    Host,
    Gpu(&'a Renderer, Vec<[f32; 2]>),
}

impl Executor<'_> {
    fn bake(self, terrain: Terrain) -> Result<String> {
        terrain.bake(|bake, grid, storm, beds| self.erode(bake, grid, storm, beds))
    }

    fn erode(
        self,
        bake: &mut Bake,
        grid: &Grid,
        storm: &Erode,
        beds: Option<&Bedding>,
    ) -> Result<()> {
        match self {
            Self::Host => vork_std::terrain::erode_on_cpu(bake, grid, storm, beds),
            Self::Gpu(renderer, layers) => bake.erode(grid, storm, beds, |bake, grid, storm, beds| {
                TerrainPipelines::new(renderer)?.run(renderer, bake, grid, storm, beds, &layers)
            }),
        }
    }
}

impl<'a> ErosionDevice<'a> {
    pub(crate) fn new(
        held: Option<&'a Renderer>,
        needs: DeviceNeeds,
        loss: failure::SessionLoss,
    ) -> Self {
        Self {
            held,
            opened: Default::default(),
            needs,
            loss,
        }
    }

    pub(crate) fn into_opened(self) -> Option<Renderer> {
        self.opened.into_inner().flatten()
    }

    fn renderer(&self) -> Result<Option<&Renderer>> {
        self.loss.check()?;
        if let Some(held) = self.held {
            held.errors.check()?;
            return Ok(Some(held));
        }
        if let Some(opened) = self.opened.get() {
            return Ok(opened.as_ref());
        }
        let opened = match Renderer::providing_in(None, self.needs, self.loss.clone()) {
            Ok(renderer) => Some(renderer),
            Err(error)
                if error.is::<NoEligibleAdapter>()
                    && selected_gpu()?.is_none() =>
            {
                None
            }
            Err(error) => return Err(error.context("open renderer for terrain erosion")),
        };
        self.loss.check()?;
        Ok(self.opened.get_or_init(|| opened).as_ref())
    }

    fn executor(
        &self,
        grid: &Grid,
        storm: Option<&Erode>,
        beds: Option<&Bedding>,
    ) -> Result<Executor<'_>> {
        // A single dry step only needs the local thermal stencil.
        if !storm.is_some_and(|storm| storm.steps > 0 && (storm.rain > 0. || storm.steps > 1)) {
            return Ok(Executor::Host);
        }
        let Some(layers) = gpu_beds(beds) else {
            return Ok(Executor::Host);
        };
        let Some(renderer) = self.renderer()? else {
            return Ok(Executor::Host);
        };
        Ok(if fits(&renderer.device.limits(), grid, &layers) {
            Executor::Gpu(renderer, layers)
        } else {
            Executor::Host
        })
    }

    fn bake(&self, terrain: Terrain) -> Result<String> {
        self.executor(&terrain.grid, terrain.storm(), terrain.bedding.as_ref())?
            .bake(terrain)
    }
}

pub(crate) fn bake_cached(
    device: Option<&ErosionDevice<'_>>,
    argument: &str,
    cache: &disk_cache::Store,
    mut key: blake3::Hasher,
) -> Result<String> {
    let terrain = Terrain::parse(argument)?;
    let executor = match device {
        Some(device) => {
            device.executor(&terrain.grid, terrain.storm(), terrain.bedding.as_ref())?
        }
        None => Executor::Host,
    };
    // A host bake must never seed a GPU bake.
    // The key depends on the selected arithmetic, not on the command.
    match &executor {
        Executor::Host => key.update(b"terrain-host"),
        Executor::Gpu(renderer, _) => {
            key.update(disk_cache::device_identity(&renderer.adapter_info).as_bytes())
        }
    };
    let path = cache.path("std-geometry", 1, key.finalize());
    if let Some(result) = disk_cache::read(&path).and_then(|bytes| String::from_utf8(bytes).ok()) {
        return Ok(result);
    }
    let result = executor.bake(terrain)?;
    let _ = disk_cache::write(&path, result.as_bytes());
    Ok(result)
}
/// Erosion, river incision included, reads only its starting grids, the storm
/// and the bed table, so its result is cached by exactly those and by the
/// arithmetic selected to run it. Loading an unchanged eroded terrain again,
/// in a new process or after an unrelated edit, restores the result instead
/// of simulating any of it.
pub(crate) fn erode_cached(
    device: Option<&ErosionDevice<'_>>,
    bake: &mut Bake,
    grid: &Grid,
    storm: &Erode,
    beds: Option<&Bedding>,
) -> Result<()> {
    let executor = match device {
        Some(device) => device.executor(grid, Some(storm), beds)?,
        None => Executor::Host,
    };
    let mut key = blake3::Hasher::new();
    key.update(env!("VORK_BUILD_ID").as_bytes());
    match &executor {
        Executor::Host => key.update(b"terrain-host"),
        Executor::Gpu(renderer, _) => key.update(disk_cache::device_identity(&renderer.adapter_info).as_bytes()),
    };
    // Destructure every input so a new field cannot be left out of the key.
    let Grid { rows, cols, spacing } = *grid;
    let Erode { steps, rain, repose } = *storm;
    for word in [rows as u64, cols as u64, spacing.to_bits(), steps as u64, rain.to_bits(), repose.to_bits()] {
        key.update(&word.to_le_bytes());
    }
    let column = |key: &mut blake3::Hasher, values: &[f64]| {
        key.update(&(values.len() as u64).to_le_bytes());
        key.update(bytemuck::cast_slice(values));
    };
    key.update(&[u8::from(beds.is_some())]);
    if let Some(Bedding { origin, height, work, hard }) = beds {
        for values in [origin, height, work, hard] {
            column(&mut key, values);
        }
    }
    let Bake { rock, exported, talus, soil, flow, wear, deposit } = &*bake;
    key.update(&exported.to_bits().to_le_bytes());
    for values in [rock, talus, soil, flow, wear, deposit] {
        column(&mut key, values);
    }
    let path = disk_cache::Store::host().path("terrain-erosion", 2, key.finalize());
    if let Some(cached) = disk_cache::read_mapped(&path) && restore(bake, &cached) {
        return Ok(());
    }
    #[cfg(test)]
    EROSIONS.with(|count| count.set(count.get() + 1));
    executor.erode(bake, grid, storm, beds)?;
    let Bake { rock, exported, talus, soil, flow, wear, deposit } = &*bake;
    let exported = exported.to_le_bytes();
    let _ = disk_cache::write_parts(&path, &[&exported, bytemuck::cast_slice(rock), bytemuck::cast_slice(talus),
        bytemuck::cast_slice(soil), bytemuck::cast_slice(flow), bytemuck::cast_slice(wear), bytemuck::cast_slice(deposit)]);
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// Whole erosions this thread ran rather than restored.
    pub(crate) static EROSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Copy a cached erosion result over the starting grids. A payload of another
/// size is a miss.
fn restore(bake: &mut Bake, cached: &[u8]) -> bool {
    let cells = bake.rock.len();
    let Some((exported, grids)) = cached.split_first_chunk::<8>() else { return false };
    if grids.len() != 6 * cells * 8 {
        return false;
    }
    let Bake { rock, exported: total, talus, soil, flow, wear, deposit } = bake;
    *total = f64::from_le_bytes(*exported);
    for (values, bytes) in [rock, talus, soil, flow, wear, deposit].into_iter().zip(grids.chunks_exact(cells * 8)) {
        for (value, bytes) in values.iter_mut().zip(bytes.chunks_exact(8)) {
            *value = f64::from_le_bytes(bytes.try_into().unwrap());
        }
    }
    true
}

fn gpu_beds(beds: Option<&Bedding>) -> Option<Vec<[f32; 2]>> {
    let Some(beds) = beds else {
        return Some(vec![[0.; 2]]);
    };
    let layers: Vec<_> = beds
        .height
        .iter()
        .zip(&beds.work)
        .map(|(&h, &w)| [h as f32, w as f32])
        .collect();
    // Both axes are searched and divided into intervals by the shader. Check
    // the exact rounded table that will be uploaded, including the seam.
    layers
        .windows(2)
        .all(|pair| {
            let [height, work] = pair[1];
            let thickness = height - pair[0][0];
            let cost = work - pair[0][1];
            let resistance = cost / thickness;
            height.is_finite()
                && work.is_finite()
                && thickness > 0.
                && cost > 0.
                && resistance.is_finite()
                && resistance > 0.
        })
        .then_some(layers)
}

fn fits(limits: &w::Limits, grid: &Grid, layers: &[[f32; 2]]) -> bool {
    let max = vork_limits::storage_binding_bytes(
        limits.max_buffer_size,
        limits.max_storage_buffer_binding_size,
    );
    let cells = grid.cols as u64 * grid.rows as u64;
    let bed_bytes = std::mem::size_of_val(layers) as u64;
    cells <= u64::from(u32::MAX) && cells * 16 <= max && bed_bytes <= max
}

fn dispatch(grid: &Grid, limit: u32) -> Result<([u32; 3], [u32; 2], u32)> {
    let groups = [grid.cols as u32, grid.rows as u32].map(|axis| axis.div_ceil(8));
    let axis_tiles = groups.map(|axis| axis.div_ceil(limit));
    let extent = [
        groups[0].div_ceil(axis_tiles[0]),
        groups[1].div_ceil(axis_tiles[1]),
    ];
    let tile_count = axis_tiles[0] * axis_tiles[1];
    ensure!(
        tile_count <= limit,
        "terrain dispatch needs {tile_count} tile layers (device limit {limit})"
    );
    Ok((
        [extent[0], extent[1], tile_count],
        extent.map(|n| n * 8),
        axis_tiles[0],
    ))
}

#[derive(Clone, Copy)]
#[repr(u32)]
enum Binding {
    Params = 0,
    Ground = 1,
    Fluid = 2,
    Pipes = 3,
    Scratch = 4,
    Slide = 5,
    Reference = 6,
    Beds = 7,
}

impl Binding {
    const ALL: [Self; 8] = [
        Self::Params,
        Self::Ground,
        Self::Fluid,
        Self::Pipes,
        Self::Scratch,
        Self::Slide,
        Self::Reference,
        Self::Beds,
    ];

    #[cfg(test)]
    fn shader_name(self) -> &'static str {
        match self {
            Self::Params => "p",
            Self::Ground => "ground",
            Self::Fluid => "fluid",
            Self::Pipes => "pipes",
            Self::Scratch => "scratch",
            Self::Slide => "slide",
            Self::Reference => "reference",
            Self::Beds => "beds",
        }
    }

    fn entry(self) -> w::BindGroupLayoutEntry {
        let ty = match self {
            Self::Params => w::BufferBindingType::Uniform,
            Self::Reference | Self::Beds => w::BufferBindingType::Storage { read_only: true },
            _ => w::BufferBindingType::Storage { read_only: false },
        };
        w::BindGroupLayoutEntry {
            binding: self as u32,
            visibility: w::ShaderStages::COMPUTE,
            ty: w::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }
    }
}

pub(crate) fn layout_entries() -> [w::BindGroupLayoutEntry; 8] {
    Binding::ALL.map(Binding::entry)
}

pub(crate) const SHADERS: [&native::Compiled; 5] = [
    &native::TERRAIN_EROSION_OUTFLUX,
    &native::TERRAIN_EROSION_EXCHANGE,
    &native::TERRAIN_EROSION_GATHER,
    &native::TERRAIN_EROSION_WEATHER,
    &native::TERRAIN_EROSION_SLUMP,
];

pub(crate) struct TerrainPipelines {
    layout: w::BindGroupLayout,
    passes: Vec<w::ComputePipeline>,
}

impl TerrainPipelines {
    pub(crate) fn new(renderer: &Renderer) -> Result<Self> {
        let device = &renderer.device;
        let entries = layout_entries();
        let layout = device.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("terrain erosion"),
            entries: &entries,
        });
        let passes = SHADERS
            .into_iter()
            .map(|shader| {
                let pipeline = pipelines::ComputePipeline::shipped(
                    renderer,
                    shader,
                    vec![Some(entries.to_vec())],
                );
                let layout = pipeline.layout(device, shader.name, &[(0, &layout)]);
                pipeline.build(&renderer.compiler, &layout, shader.name, None)
            })
            .collect::<Result<_>>()?;
        renderer.errors.check()?;
        Ok(Self { layout, passes })
    }

    fn run(
        &self,
        renderer: &Renderer,
        bake: &mut Bake,
        grid: &Grid,
        storm: &Erode,
        bedding: Option<&Bedding>,
        layers: &[[f32; 2]],
    ) -> Result<()> {
        let device = &renderer.device;
        let queue = &renderer.queue;
        let n = bake.rock.len();
        let bytes = n as u64 * 16;
        let limits = device.limits();
        ensure!(
            fits(&limits, grid, layers),
            "terrain buffers exceed this device's limits"
        );
        let storage = w::BufferUsages::STORAGE;
        let initialized = |name, contents: &[u8], usage| {
            device.create_buffer_init(&w::util::BufferInitDescriptor {
                label: Some(name),
                contents,
                usage,
            })
        };
        let empty = |name, size, usage| {
            device.create_buffer(&w::BufferDescriptor {
                label: Some(name),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let (groups, tile_extent, tiles_x) =
            dispatch(grid, limits.max_compute_workgroups_per_dimension)?;
        let params = [
            grid.cols as u32,
            grid.rows as u32,
            (layers.len() - 1) as u32,
            (0.75 * storm.rain as f32).to_bits(),
            (grid.spacing as f32).to_bits(),
            (storm.repose.tan() as f32).to_bits(),
            tile_extent[0],
            tile_extent[1],
            tiles_x,
            0,
            0,
            0,
        ];
        let uniform = initialized(
            "terrain dimensions",
            bytemuck::cast_slice(&params),
            w::BufferUsages::UNIFORM,
        );
        let rw = storage | w::BufferUsages::COPY_SRC;
        let initial = bake.fine_ground();
        let ground = initialized("terrain solids", bytemuck::cast_slice(&initial), rw);
        drop(initial);
        let reference: Vec<[f32; 2]> = bake
            .fine_reference(bedding)
            .map(|point| point.map(|coordinate| coordinate as f32))
            .collect();
        let initial_heights = initialized(
            "terrain height and bed reference",
            bytemuck::cast_slice(&reference),
            storage,
        );
        drop(reference);
        let fluid = empty("water and suspended load", bytes, rw);
        let pipes = empty("persistent water flux", bytes, storage);
        let scratch = empty("terrain exchange", bytes, storage);
        let slide = empty("debris flux and export", bytes, rw);
        let beds = initialized("cumulative beds", bytemuck::cast_slice(layers), storage);
        let buffers = [
            (Binding::Params, &uniform),
            (Binding::Ground, &ground),
            (Binding::Fluid, &fluid),
            (Binding::Pipes, &pipes),
            (Binding::Scratch, &scratch),
            (Binding::Slide, &slide),
            (Binding::Reference, &initial_heights),
            (Binding::Beds, &beds),
        ];
        let group = device.create_bind_group(&w::BindGroupDescriptor {
            label: Some("terrain erosion"),
            layout: &self.layout,
            entries: &buffers.map(|(role, buffer)| w::BindGroupEntry {
                binding: role as u32,
                resource: buffer.as_entire_binding(),
            }),
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let passes = if storm.rain > 0. {
            &self.passes[..]
        } else {
            &self.passes[3..]
        };
        for _ in 0..storm.steps {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_bind_group(0, &group, &[]);
            for pipeline in passes {
                pass.set_pipeline(pipeline);
                pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
            }
        }
        queue.submit([encoder.finish()]);
        let staging = empty(
            "terrain readback",
            bytes,
            w::BufferUsages::MAP_READ | w::BufferUsages::COPY_DST,
        );
        let read = |source: &w::Buffer,
                    width: usize,
                    mut visit: Box<dyn FnMut(usize, &[f32]) + '_>|
         -> Result<()> {
            let size = (width * n * 4) as u64;
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(source, 0, &staging, 0, size);
            queue.submit([encoder.finish()]);
            let slice = staging.slice(..size);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(w::MapMode::Read, move |status| {
                let _ = tx.send(status);
            });
            device.poll(w::PollType::wait_indefinitely())?;
            rx.recv()??;
            {
                let mapped = slice.get_mapped_range();
                for (i, v) in bytemuck::cast_slice::<_, f32>(&mapped)
                    .chunks_exact(width)
                    .enumerate()
                {
                    visit(i, v);
                }
            }
            staging.unmap();
            Ok(())
        };
        read(
            &ground,
            4,
            Box::new(|i, v| bake.finish_ground(i, v.try_into().unwrap())),
        )?;
        read(
            &fluid,
            4,
            Box::new(|i, v| bake.finish_fluid(i, v.try_into().unwrap())),
        )?;
        read(&slide, 4, Box::new(|_, v| bake.exported += v[3] as f64))?;
        renderer.errors.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_erosion_shader_bindings_match_the_native_layout() {
        let entries = layout_entries();
        let names = Binding::ALL.map(|binding| (binding.shader_name(), binding.entry()));
        for shader in SHADERS {
            assert_eq!(shader.threads, (8, 8, 1));
            native::tests::check(shader, &[&entries]);
            native::tests::check_named_buffers(shader, &names);
        }
    }

    #[test]
    fn terrain_erosion_dispatch_tiles_both_narrow_orientations() -> Result<()> {
        let limit = 65_535;
        for (cols, rows) in [(524_281, 2), (2, 524_281)] {
            let grid = Grid {
                cols,
                rows,
                spacing: 1.,
            };
            let (groups, extent, tiles_x) = dispatch(&grid, limit)?;
            assert!(groups.iter().all(|&groups| groups <= limit));
            assert!(extent[0] * tiles_x >= cols as u32);
            assert!(extent[1] * (groups[2] / tiles_x) >= rows as u32);
            assert_eq!(groups[2], 2);
        }
        Ok(())
    }

    fn plane(grid: &Grid, base: f64, gradient: [f64; 2], marker: f64) -> Bake {
        let n = grid.cols * grid.rows;
        let mut bake = Bake {
            rock: (0..n)
                .map(|i| {
                    base - gradient[0] * (i % grid.cols) as f64
                        - gradient[1] * (i / grid.cols) as f64
                })
                .collect(),
            soil: vec![0.; n],
            talus: vec![0.; n],
            wear: vec![0.; n],
            flow: vec![0.; n],
            deposit: vec![0.; n],
            exported: 0.,
        };
        bake.rock[n / 2] -= 0.25;
        bake.soil[n / 2] = 0.25;
        bake.talus[n / 2] = marker;
        bake
    }

    #[test]
    #[ignore = "requires a render-capable GPU"]
    fn terrain_erosion_gpu_preserves_small_cuts_and_talus_direction() -> Result<()> {
        let renderer = Renderer::providing(None, DeviceNeeds::default())?;
        let pipelines = TerrainPipelines::new(&renderer)?;
        let grid = Grid {
            cols: 11,
            rows: 11,
            spacing: 1.,
        };
        let storm = Erode {
            steps: 1,
            rain: 0.,
            repose: 34_f64.to_radians(),
        };
        let n = grid.cols * grid.rows;
        let center = n / 2;
        let grade = storm.repose.tan() + 0.0001 / (0.32 * 0.25);
        for degrees in [22.5_f64, 67.5] {
            let radians = degrees.to_radians();
            let direction = [radians.cos(), radians.sin()];
            let gradient = direction.map(|v| v * grade);
            let mut flat_datum = plane(&grid, 0., gradient, 0.);
            let mut high = plane(&grid, 4128., gradient, 0.);
            let mut tag = plane(&grid, 4128., gradient, 0.25);
            let mut cpu = plane(&grid, 4128., gradient, 0.25);
            for bake in [&mut flat_datum, &mut high, &mut tag] {
                pipelines.run(&renderer, bake, &grid, &storm, None, &[[0.; 2]])?;
            }
            vork_std::terrain::erode_on_cpu(&mut cpu, &grid, &storm, None)?;
            for (i, (actual, reference)) in tag.talus.iter().zip(cpu.talus.iter()).enumerate() {
                assert!((actual - reference).abs() < 2e-6, "{degrees}° cell {i}");
            }
            let sample = center - 2;
            assert!((high.wear[sample] - 0.0001).abs() < 2e-6);
            assert!((high.wear[sample] - flat_datum.wear[sample]).abs() < 2e-6);
            let mass_error: f64 = high.soil.iter().sum::<f64>() + high.exported
                - high.wear.iter().sum::<f64>()
                - 0.25;
            assert!(mass_error.abs() < 2e-6, "{mass_error} m³");
            let mut displacement = [0.; 2];
            for i in 0..n {
                let tagged = tag.talus[i] - high.talus[i];
                displacement[0] += tagged * ((i % grid.cols) as f64 - (center % grid.cols) as f64);
                displacement[1] += tagged * ((i / grid.cols) as f64 - (center / grid.cols) as f64);
            }
            let angle = displacement[1].atan2(displacement[0]);
            assert!(
                (angle - radians).abs() < 0.002,
                "{degrees}°: {}",
                angle.to_degrees()
            );
        }
        Ok(())
    }
}

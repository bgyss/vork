//! Ray acceleration for the same indexed cubic control stream on both backends.
use super::span::{BezierGeometry, cone_count};
use crate::init;
use anyhow::{Context, Result};
use wgpu::{BlasGeometries, BufferUsages};

pub(crate) struct CurveAcceleration {
    pub control_mapping: Vec<u32>,
    pub posed_cones: bool,
    pub blas: Option<wgpu::Blas>,
    pub controls: wgpu::Buffer,
    pub segments: wgpu::Buffer,
    pub source: wgpu::Buffer,
    pub cones: Option<wgpu::Buffer>,
    boxes: Option<(wgpu::Buffer, wgpu::BlasAabbGeometrySizeDescriptor)>,
}

/// Packed endpoints and the exact parameter interval within the parent span.
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct Cone {
    start: [f32; 4],
    end: [f32; 4],
    span: u32,
    flags: u32,
    parameter: [f32; 2],
}

impl CurveAcceleration {
    /// Most ray primitives this curve's BLAS holds: one native curve or at
    /// most MAX_CONES_PER_SEGMENT round cones per span (span indices are u32).
    pub(crate) fn ray_primitive_bound(&self) -> u64 {
        self.segments.size() / 4 * u64::from(super::span::MAX_CONES_PER_SEGMENT)
    }
}

fn evaluate(p: &[[f32; 4]; 4], t: f32) -> [f32; 4] {
    let lerp = |a: f32, b: f32| (b - a).mul_add(t, a);
    std::array::from_fn(|i| {
        let q = lerp(p[1][i], p[2][i]);
        lerp(
            lerp(lerp(p[0][i], p[1][i]), q),
            lerp(q, lerp(p[2][i], p[3][i])),
        )
    })
}

fn lower_cones(geometry: &BezierGeometry) -> Result<(Vec<Cone>, Vec<[f32; 6]>)> {
    let mut cones = Vec::new();
    let mut boxes = Vec::new();
    for (id, &first) in geometry.segments.iter().enumerate() {
        let p: &[[f32; 4]; 4] = geometry.controls[first as usize..first as usize + 4].try_into()?;
        let strand = geometry.source[id][1];
        let root = id == 0 || geometry.source[id - 1][1] != strand;
        let tip = geometry.source.get(id + 1).is_none_or(|s| s[1] != strand);
        let count = cone_count(p);
        let mut start = p[0];
        for step in 0..count {
            let t = (step + 1) as f32 / count as f32;
            let end = if step + 1 == count {
                p[3]
            } else {
                evaluate(p, t)
            };
            boxes.push(std::array::from_fn(|i| {
                let k = i % 3;
                if i < 3 {
                    (start[k] - start[3]).min(end[k] - end[3])
                } else {
                    (start[k] + start[3]).max(end[k] + end[3])
                }
            }));
            cones.push(Cone {
                start,
                end,
                span: u32::try_from(id)?,
                flags: u32::from(root && step == 0) | (u32::from(tip && step + 1 == count) << 1),
                parameter: [step as f32 / count as f32, t],
            });
            start = end;
        }
    }
    Ok((cones, boxes))
}

impl CurveAcceleration {
    pub(crate) fn upload(
        d: &wgpu::Device,
        backend: wgpu::Backend,
        geometry: &BezierGeometry,
        rays: bool,
        dynamic: bool,
    ) -> Result<Self> {
        let control_count = u32::try_from(geometry.controls.len())?;
        let segment_count = u32::try_from(geometry.segments.len())?;
        for (label, bytes) in [
            ("curve controls", u64::from(control_count) * 16),
            ("curve span records", u64::from(segment_count) * 20),
        ] {
            crate::gpu_memory::storage_binding(
                &d.limits(),
                label,
                bytes,
                "split the strands across geometries",
            )?;
        }
        let native = rays && backend == wgpu::Backend::Metal;
        let input = if native {
            BufferUsages::BLAS_INPUT
        } else {
            BufferUsages::empty()
        };
        let controls = init(
            d,
            "curve controls",
            bytemuck::cast_slice(&geometry.controls),
            BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC | input,
        );
        // A native refit can reuse only immutable index topology. The generic
        // chunked upload adds COPY_DST, so initialize this small table mapped.
        let indices: &[u8] = bytemuck::cast_slice(&geometry.segments);
        let segments = crate::gpu_memory::buffer_init_with(
            d,
            "curve span indices",
            indices.len(),
            if native {
                BufferUsages::BLAS_INPUT
            } else {
                BufferUsages::STORAGE
            },
            usize::MAX,
            |start, view| crate::gpu_memory::copy_init_chunk(indices, start, view),
        );
        // Key and strand are authored identities. The other three values avoid
        // searching for strand endpoints while reconstructing each ray hit.
        let mut spans = Vec::with_capacity(geometry.segments.len());
        for strand in geometry.source.chunk_by(|a, b| a[1] == b[1]) {
            let reciprocal = (1.0 / strand.len() as f32).to_bits();
            for (i, &[key, id]) in strand.iter().enumerate() {
                spans.push([
                    geometry.segments[spans.len()],
                    key,
                    id,
                    i as u32,
                    reciprocal,
                ]);
            }
        }
        let source = init(
            d,
            "curve span shading coordinates",
            bytemuck::cast_slice(&spans),
            BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        );
        let control_mapping = if dynamic {
            super::positions_changed(geometry)
        } else {
            Vec::new()
        };
        if dynamic || !rays {
            return Ok(Self {
                control_mapping,
                posed_cones: dynamic && rays && !native,
                blas: None,
                controls,
                segments,
                source,
                cones: None,
                boxes: None,
            });
        }
        let (size, boxes, cones) = if native {
            (
                wgpu::BlasGeometrySizeDescriptors::Curves {
                    control_count,
                    segment_count,
                },
                None,
                None,
            )
        } else {
            let (cones, bounds) = lower_cones(geometry)?;
            crate::gpu_memory::storage_binding(
                &d.limits(),
                "curve cone hits",
                std::mem::size_of_val(cones.as_slice()) as u64,
                "split the strands across geometries",
            )?;
            let size = wgpu::BlasAabbGeometrySizeDescriptor {
                count: u32::try_from(cones.len()).context("curve cone count exceeds u32")?,
                flags: wgpu::AccelerationStructureGeometryFlags::NO_DUPLICATE_ANY_HIT_INVOCATION,
            };
            let boxes = init(
                d,
                "curve cone bounds",
                bytemuck::cast_slice(&bounds),
                BufferUsages::BLAS_INPUT | BufferUsages::COPY_DST,
            );
            let cones = init(
                d,
                "curve cone hits",
                bytemuck::cast_slice(&cones),
                BufferUsages::STORAGE | BufferUsages::COPY_DST,
            );
            (
                wgpu::BlasGeometrySizeDescriptors::Aabbs {
                    descriptors: vec![size.clone()],
                },
                Some((boxes, size)),
                Some(cones),
            )
        };
        let blas = d.create_blas(
            &wgpu::CreateBlasDescriptor {
                label: Some("smooth curve strands"),
                flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                update_mode: wgpu::AccelerationStructureUpdateMode::PreferUpdate,
            },
            size,
        );
        Ok(Self {
            control_mapping,
            posed_cones: false,
            blas: Some(blas),
            controls,
            segments,
            source,
            cones,
            boxes,
        })
    }

    pub(crate) fn build(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(blas) = &self.blas else { return };
        let geometry = match &self.boxes {
            Some((bounds, size)) => BlasGeometries::AabbGeometries(vec![wgpu::BlasAabbGeometry {
                size,
                buffer: bounds,
                offset: 0,
                stride: 24,
            }]),
            None => BlasGeometries::Curves {
                controls: &self.controls,
                indices: &self.segments,
            },
        };
        encoder.build_acceleration_structures(
            [&wgpu::BlasBuildEntry { blas, geometry }],
            std::iter::empty(),
        );
    }
}

/// A frame slot owns its posed controls, cone buffers and BLAS. Fixed primitive
/// addresses permit refit while the active cone count follows the current bend.
pub(crate) struct PosedCurves {
    pub blas: wgpu::Blas,
    pub cones: Option<wgpu::Buffer>,
    procedural: Option<(
        wgpu::ComputePipeline,
        wgpu::BindGroup,
        wgpu::Buffer,
        wgpu::BlasAabbGeometrySizeDescriptor,
    )>,
}
impl PosedCurves {
    pub(crate) fn new(
        r: &crate::Renderer,
        shape: &CurveAcceleration,
        controls: &wgpu::Buffer,
    ) -> Result<Self> {
        let d = &r.device;
        let count = u32::try_from(shape.source.size() / 20)?;
        let (size, cones, procedural) = if r.adapter_info.backend == wgpu::Backend::Metal {
            (
                wgpu::BlasGeometrySizeDescriptors::Curves {
                    control_count: u32::try_from(controls.size() / 16)?,
                    segment_count: count,
                },
                None,
                None,
            )
        } else {
            let count = count
                .checked_mul(12)
                .context("posed curve cone count overflow")?;
            crate::gpu_memory::storage_binding(
                &d.limits(),
                "posed curve cones",
                u64::from(count) * 48,
                "split the moving strands across geometries",
            )?;
            let buffer = |label, size, usage| {
                crate::gpu_memory::buffer(
                    d,
                    &wgpu::BufferDescriptor {
                        label: Some(label),
                        size,
                        usage,
                        mapped_at_creation: false,
                    },
                )
            };
            let cones = buffer(
                "posed curve cones",
                u64::from(count) * 48,
                BufferUsages::STORAGE,
            );
            let boxes = buffer(
                "posed curve bounds",
                u64::from(count) * 24,
                BufferUsages::STORAGE | BufferUsages::BLAS_INPUT,
            );
            let module = crate::timing::shader_module(
                d,
                wgpu::ShaderModuleDescriptor {
                    label: Some("posed curve bounds"),
                    source: wgpu::ShaderSource::Wgsl(include_str!("posed_cones.wgsl").into()),
                },
            );
            let pipeline = r.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("posed curve bounds"),
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: r.compiler.cache(),
            });
            let entries: Vec<_> = [controls, &shape.source, &cones, &boxes]
                .into_iter()
                .enumerate()
                .map(|(i, b)| crate::entry(i as u32, b.as_entire_binding()))
                .collect();
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("posed curve bounds"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &entries,
            });
            let size = wgpu::BlasAabbGeometrySizeDescriptor {
                count,
                flags: wgpu::AccelerationStructureGeometryFlags::NO_DUPLICATE_ANY_HIT_INVOCATION,
            };
            (
                wgpu::BlasGeometrySizeDescriptors::Aabbs {
                    descriptors: vec![size.clone()],
                },
                Some(cones),
                Some((pipeline, bind, boxes, size)),
            )
        };
        let blas = d.create_blas(
            &wgpu::CreateBlasDescriptor {
                label: Some("posed curve acceleration"),
                flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                update_mode: wgpu::AccelerationStructureUpdateMode::PreferUpdate,
            },
            size,
        );
        Ok(Self {
            blas,
            cones,
            procedural,
        })
    }
    pub(crate) fn build(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        shape: &CurveAcceleration,
        controls: &wgpu::Buffer,
    ) {
        let geometry = if let Some((pipeline, bind, boxes, size)) = &self.procedural {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("posed curve bounds"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind, &[]);
            let groups = size.count.div_ceil(64);
            pass.dispatch_workgroups(groups.min(65535), groups.div_ceil(65535), 1);
            drop(pass);
            BlasGeometries::AabbGeometries(vec![wgpu::BlasAabbGeometry {
                size,
                buffer: boxes,
                offset: 0,
                stride: 24,
            }])
        } else {
            BlasGeometries::Curves {
                controls,
                indices: &shape.segments,
            }
        };
        encoder.build_acceleration_structures(
            [&wgpu::BlasBuildEntry {
                blas: &self.blas,
                geometry,
            }],
            std::iter::empty(),
        );
    }
}

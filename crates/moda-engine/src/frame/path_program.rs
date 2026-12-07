//! A paint unit supplies a fragment function. Its path uses the regular phase
//! vertex streams, compact instance and placement columns, masks and blend state.
use super::*;
use crate::paint::{ImageSlot, PathProgramSource};
use std::{
    collections::HashMap,
    hash::{BuildHasher, Hash, Hasher},
    sync::Arc,
};

type Pipelines = HashMap<(u32, u32, BlendMode, StrokeStencil), wgpu::RenderPipeline>;

type CoveragePipelines = HashMap<(u32, u32, bool), wgpu::RenderPipeline>;

#[derive(Default)]
pub(super) struct Installed {
    sources: Arc<[PathProgramSource]>,
    modules: HashMap<u32, wgpu::ShaderModule>,
    pipelines: Arc<Pipelines>,
    coverage: Arc<CoveragePipelines>,
    stroke_reporters: HashMap<u32, wgpu::RenderPipeline>,
    mask_pipelines: Arc<HashMap<crate::effects::mask::MaskProgramKey, wgpu::RenderPipeline>>,
    inputs: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    words: Vec<u32>,
    images: Arc<[ImageSlot]>,
    layout: Option<(wgpu::BindGroupLayout, wgpu::PipelineLayout)>,
    samplers: Option<wgpu::Buffer>,
    views: Vec<Arc<wgpu::TextureView>>,
    unit_hashes: Vec<u64>,
    errors: Option<wgpu::Buffer>,
}

impl Installed {
    /// Add only this draw's installed code and the storage words its fragment reads.
    fn hash_binding(&self, binding: &moda_scene::paint::PathProgram, hash: &mut rustc_hash::FxHasher) {
        let unit = binding.unit as usize;
        self.unit_hashes.get(unit).hash(hash);
        if let Some(source) = self.sources.get(unit) {
            for &offset in &source.input_words {
                self.words.get(binding.inputs as usize + offset as usize).hash(hash);
            }
            for &(mask, bit, offset) in &source.image_inputs {
                let base = binding.inputs as usize;
                if self.words.get(base + mask as usize).is_some_and(|w| w & bit != 0) {
                    self.words.get(base + offset as usize).and_then(|&slot| self.images.get(slot as usize).map(ImageSlot::revision)).hash(hash);
                }
            }
            if source.time {
                self.words.get(binding.clock as usize).hash(hash);
            }
        }
    }

    pub(super) fn revision<'a>(&self, bindings: impl IntoIterator<Item = &'a moda_scene::paint::PathProgram>) -> Option<u64> {
        let mut hash = rustc_hash::FxHasher::default();
        let mut bindings = bindings.into_iter().peekable();
        bindings.peek()?;
        for binding in bindings {
            self.hash_binding(binding, &mut hash);
        }
        Some(hash.finish())
    }

    pub(super) fn mask_revisions(&self, masks: &[crate::seams::MaskPlan], picture_projection: [f32; 4]) -> Vec<Option<u64>> {
        let mut revisions = Vec::new();
        if !self.sources.is_empty() {
            for (index, mask) in masks.iter().enumerate() {
                if let Some(revision) = self.revision(mask.paint_bindings()) {
                    let revision = rustc_hash::FxBuildHasher.hash_one((revision, picture_projection.map(f32::to_bits)));
                    revisions.resize(index + 1, None);
                    revisions[index] = Some(revision);
                }
            }
        }
        revisions
    }

    pub(super) fn capture_revision(&self, group: &crate::seams::LayerBlurGroup) -> Option<u64> {
        if self.sources.is_empty() { return None; }
        self.revision(group.content.programs())
    }

    pub(super) fn snapshot(&self) -> (Arc<Pipelines>, Arc<CoveragePipelines>, Option<wgpu::BindGroup>) {
        (
            self.pipelines.clone(),
            self.coverage.clone(),
            self.inputs.as_ref().map(|p| p.1.clone()),
        )
    }
}

/// Direct mask layers and visible paths use the same picture-space geometry check.
pub(super) struct MaskCoverage {
    pub streams: VertexStreams,
    pub group: wgpu::BindGroup,
    pub draws: Vec<(u32, u32, u32, bool)>, // unit, first vertex, vertex count, stroke
}

pub(super) struct CoverageDraw<'a> {
    pub unit: u32,
    pub stroke: bool,
    pub streams: &'a VertexStreams,
    pub group: &'a wgpu::BindGroup,
    pub first: u32,
    pub count: u32,
    pub instance: u32,
}

impl MaskCoverage {
    pub(super) fn coverage_draws(&self) -> impl Iterator<Item = CoverageDraw<'_>> + Clone {
        self.draws.iter().enumerate().map(|(index, &(unit, first, count, stroke))| CoverageDraw {
            unit, first, count, stroke, streams: &self.streams, group: &self.group, instance: index as u32,
        })
    }
}

impl<'a> CoverageDraw<'a> {
    pub(super) fn record(&self, pass: &mut crate::gpu_profile::CountedPass<'a>,
        pipeline: &'a wgpu::RenderPipeline, frame: &'a wgpu::BindGroup,
        mask: &'a wgpu::BindGroup, inputs: &'a wgpu::BindGroup) {
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, frame, &[]);
        pass.set_bind_group(1, self.group, &[]);
        pass.set_bind_group(2, mask, &[]);
        pass.set_bind_group(3, inputs, &[]);
        self.streams.draw(pass, &mut None, self.first..self.first + self.count, self.instance..self.instance + 1);
    }
}

struct StrokeCheck {
    coverage: wgpu::RenderBundle,
    group: wgpu::BindGroup,
    instance: u32,
}

/// Rasterize with the picture's triangle order and stencil test. Fragment storage
/// side effects can execute before stencil, so report only the surviving color
/// writes in a second pass. The same temporary attachments serve every band.
pub(super) struct StrokeChecks {
    draws: Vec<StrokeCheck>,
    reporter: wgpu::RenderPipeline,
    errors: wgpu::Buffer,
}

/// The marker is sampled by the reporter. The optional multisample attachment
/// resolves into it. A resumed page cannot clear the color it will load again.
pub(super) fn stroke_check_attachments(
    size: wgpu::Extent3d, format: wgpu::TextureFormat, samples: u32,
    reusable_color: bool, reusable_marker: bool,
) -> (Option<wgpu::TextureDescriptor<'static>>, Option<wgpu::TextureDescriptor<'static>>) {
    use wgpu::TextureUsages as U;
    let texture = |sample_count, usage| wgpu::TextureDescriptor {
        label: Some("Programmed stroke diagnostics"),
        size, mip_level_count: 1, sample_count,
        dimension: wgpu::TextureDimension::D2, format, usage, view_formats: &[],
    };
    (
        (!reusable_marker).then(|| texture(1, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING)),
        (samples > 1 && !reusable_color).then(|| texture(samples, U::RENDER_ATTACHMENT)),
    )
}

impl StrokeChecks {
    pub(super) fn encode(&self, engine: &Engine, encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView, fresh_color: Option<(&wgpu::TextureView, &wgpu::TextureView)>,
        scissor: Option<[u32; 4]>, viewport: Option<[f32; 4]>) {
        let device = &engine.gpu.device;
        let samples = depth.texture().sample_count();
        // A fresh page clears color before drawing. Its marker must also be
        // readable as a texture, which is not guaranteed for a present target.
        let reusable_marker = fresh_color.map(|(_, resolved)| resolved)
            .filter(|resolved| resolved.texture().usage().contains(wgpu::TextureUsages::TEXTURE_BINDING));
        let (marker_desc, msaa_desc) = stroke_check_attachments(
            depth.texture().size(), engine.frame_format, samples, fresh_color.is_some(), reusable_marker.is_some(),
        );
        let view = |desc| engine.scratch.view(&engine.scratch.texture(device, &desc));
        let resolved_view = marker_desc.map(view).unwrap_or_else(|| reusable_marker.unwrap().clone());
        let msaa_view = (samples > 1).then(|| {
            msaa_desc.map(view).unwrap_or_else(|| fresh_color.unwrap().0.clone())
        });
        let bind = |index, resource| device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Programmed stroke diagnostic report"),
            layout: &self.reporter.get_bind_group_layout(index),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource }],
        });
        let marker = bind(0, wgpu::BindingResource::TextureView(&resolved_view));
        let errors = bind(2, self.errors.as_entire_binding());
        for draw in &self.draws {
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Resolve programmed stroke diagnostic coverage"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: msaa_view.as_ref().unwrap_or(&resolved_view),
                        resolve_target: msaa_view.as_ref().map(|_| &resolved_view),
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: if samples > 1 { wgpu::StoreOp::Discard } else { wgpu::StoreOp::Store },
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth, depth_ops: None, stencil_ops: Some(StrokeStencil::CLEAR),
                    }),
                    ..Default::default()
                });
                if let Some([x, y, w, h]) = scissor { pass.set_scissor_rect(x, y, w, h); }
                if let Some([x, y, w, h]) = viewport { pass.set_viewport(x, y, w, h, 0., 1.); }
                pass.execute_bundles(std::iter::once(&draw.coverage));
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Report programmed stroke diagnostic errors"),
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth, depth_ops: None, stencil_ops: None,
                }),
                ..Default::default()
            });
            if let Some([x, y, w, h]) = scissor { pass.set_scissor_rect(x, y, w, h); }
            pass.set_pipeline(&self.reporter);
            pass.set_bind_group(0, &marker, &[]);
            pass.set_bind_group(1, &draw.group, &[]);
            pass.set_bind_group(2, &errors, &[]);
            pass.draw(0..3, draw.instance..draw.instance + 1);
        }
    }
}

impl Engine {
    fn stroke_reporter(&self, samples: u32) -> wgpu::RenderPipeline {
        let mut programs = self.path_programs.borrow_mut();
        programs.stroke_reporters.entry(samples).or_insert_with(|| {
            let device = &self.gpu.device;
            let binding = |ty| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Programmed stroke diagnostic report"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None,
                }],
            });
            let marker = binding(wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2, multisampled: false,
            });
            let errors = binding(wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: false },
                has_dynamic_offset: false, min_binding_size: None,
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Programmed stroke diagnostic report"),
                bind_group_layouts: &[Some(&marker), Some(&self.layouts.solid_bgl), Some(&errors)],
                ..Default::default()
            });
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Programmed stroke diagnostic report"),
                source: wgpu::ShaderSource::Wgsl(concat!(
                    include_str!("../paint/program-record.wgsl"), "\n",
                    include_str!("../paint/program-errors.wgsl"), "\n",
                    include_str!("../paint/stroke-diagnostics.wgsl"),
                ).into()),
            });
            moda_text_draw::device::create_render_pipeline(device, &wgpu::RenderPipelineDescriptor {
                label: Some("Programmed stroke diagnostic report"),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("diagnosticVertex"),
                    compilation_options: Default::default(), buffers: &[] },
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("reportStrokeError"),
                    compilation_options: Default::default(), targets: &[] }),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: crate::depth::FORMAT, depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always), stencil: Default::default(),
                    bias: Default::default(),
                }),
                primitive: Default::default(),
                multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
                multiview_mask: None, cache: None,
            })
        }).clone()
    }

    pub(super) fn record_stroke_checks<'a>(&self, samples: u32, draws: impl Iterator<Item = CoverageDraw<'a>>,
        frame: &'a wgpu::BindGroup, mask: &'a wgpu::BindGroup, inputs: &'a wgpu::BindGroup,
        pipelines: &'a CoveragePipelines) -> Option<StrokeChecks> {
        let mut draws = draws.peekable();
        draws.peek()?;
        let errors = self.path_programs.borrow().errors.clone()?;
        let draws = draws.map(|draw| {
            let mut bundle = crate::gpu_profile::CountedPass::bundle(self.gpu.device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
                label: Some("Programmed stroke diagnostic coverage"),
                color_formats: &[Some(self.frame_format)],
                depth_stencil: Some(wgpu::RenderBundleDepthStencil {
                    format: crate::depth::FORMAT, depth_read_only: true, stencil_read_only: false,
                }),
                sample_count: samples, multiview: None,
            }));
            draw.record(&mut bundle, &pipelines[&(draw.unit, samples, true)], frame, mask, inputs);
            StrokeCheck {
                coverage: bundle.finish_bundle("stroke diagnostic coverage").expect("recorded coverage bundle"),
                group: draw.group.clone(), instance: draw.instance,
            }
        }).collect();
        Some(StrokeChecks { draws, reporter: self.stroke_reporter(samples), errors })
    }
}

impl ProgramBody {
    pub(super) fn record(&self, fill_alpha: f32, stroke_alpha: f32, depth: f32, clip: [f32; 4]) -> SolidPathInstance {
        SolidPathInstance {
            fill_color: self.bounds,
            stroke_color: [fill_alpha, stroke_alpha, f32::from_bits(self.binding.site), u32::from(self.stroke) as f32],
            slot: 0, _reserved: [self.binding.inputs, self.binding.clock], depth, page_clip_bounds: clip,
        }
    }
}

impl Engine {
    /// Publish the table before submitting a frame. A worker owns its buffer.
    pub fn set_path_programs(
        &self,
        sources: &Arc<[PathProgramSource]>,
        words: &[u32],
        images: &Arc<[ImageSlot]>,
        errors: Option<&wgpu::Buffer>,
    ) -> Result<bool> {
        let mut p = self.path_programs.borrow_mut();
        let code = !Arc::ptr_eq(&p.sources, sources) && p.sources != *sources;
        let binding_changed = p.errors.as_ref() != errors;
        let image_change = !Arc::ptr_eq(&p.images, images) && !p.images.iter().map(ImageSlot::revision).eq(images.iter().map(ImageSlot::revision));
        if !code && !binding_changed && !image_change && p.words == words {
            return Ok(false);
        }
        let device = &self.gpu.device;
        let count = u32::try_from(images.len())?;
        let size = std::mem::size_of_val(words) as u64;
        let limits = device.limits();
        anyhow::ensure!(size <= limits.max_storage_buffer_binding_size, "path material inputs exceed the device storage binding limit");
        if !words.is_empty() { errors.context("missing path error word")?; }
        let new_layout = !words.is_empty() && (p.layout.is_none() || p.images.len() != images.len());
        if new_layout {
            moda_text_draw::device::PaintFragment::PATH.check(device, count, "canvas paint")?;
        }
        let previous = p.sources.clone();
        let old_images = p.images.clone();
        if code {
            p.modules
                .retain(|unit, _| p_source_unchanged(*unit, &previous, sources));
            Arc::make_mut(&mut p.pipelines)
                .retain(|(unit, _, _, _), _| p_source_unchanged(*unit, &previous, sources));
            Arc::make_mut(&mut p.coverage)
                .retain(|(unit, _, _), _| p_source_unchanged(*unit, &previous, sources));
            Arc::make_mut(&mut p.mask_pipelines)
                .retain(|(unit, _, _), _| p_source_unchanged(*unit, &previous, sources));
            p.sources = sources.clone();
            p.unit_hashes = sources.iter().map(|source| rustc_hash::FxBuildHasher.hash_one(source)).collect();
        }
        let resize = p.words.len() != words.len() || binding_changed;
        if new_layout {
            p.layout = Some(self.layouts.paint_layout(&self.gpu.device, count));
        }
        p.errors = errors.cloned();
        if !words.is_empty() && (resize || image_change || p.inputs.is_none()) {
            use wgpu::util::DeviceExt;
            let buf = p.inputs.as_ref().filter(|(b, _)| b.size() == size).map(|(b, _)| b.clone())
                .unwrap_or_else(|| device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Path material inputs and clocks"), size,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
                }));
            if p.samplers.is_none() || !old_images.iter().map(|s| s.sampler).eq(images.iter().map(|s| s.sampler)) {
                let mut samplers: Vec<_> = images.iter().map(|s| s.sampler).collect();
                if samplers.is_empty() { samplers.push(0); }
                if std::env::var_os("MODA_PIPELINE_STATS").is_some() {
                    let _ = writeln!(std::io::stderr(), "canvas paint sampler storage bytes={}", samplers.len() * 4);
                }
                p.samplers = Some(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Canvas paint sampler flags"), contents: bytemuck::cast_slice(&samplers),
                    usage: wgpu::BufferUsages::STORAGE,
                }));
            }
            let mut entries = vec![
                wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: errors.context("missing path error word")?.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: p.samplers.as_ref().unwrap().as_entire_binding() },
            ];
            let views = images.iter().map(|s| s.frame.view(device, &self.gpu.queue)).collect::<Result<Vec<_>>>()?;
            let refs: Vec<_> = views.iter().map(Arc::as_ref).collect();
            if !refs.is_empty() { entries.push(wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureViewArray(&refs) }); }
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Path material inputs"), layout: &p.layout.as_ref().unwrap().0, entries: &entries,
            });
            p.views = views;
            p.inputs = Some((buf, group));
        }
        if words.is_empty() { p.inputs = None; p.samplers = None; p.views.clear(); }
        p.images = images.clone();
        if let Some((buf, _)) = &p.inputs {
            let first = if resize {
                0
            } else {
                words
                    .iter()
                    .zip(&p.words)
                    .take_while(|(a, b)| a == b)
                    .count()
            };
            let end = if resize {
                words.len()
            } else {
                words
                    .iter()
                    .zip(&p.words)
                    .rposition(|(a, b)| a != b)
                    .map_or(first, |i| i + 1)
            };
            if first < end {
                self.gpu.queue.write_buffer(
                    buf,
                    first as u64 * 4,
                    bytemuck::cast_slice(&words[first..end]),
                );
            }
        }
        let text_sources = if code {
            let units = sources.iter().map(|s| Ok(s.mask_library()?.replace("@group(3)", "@group(1)")))
                .collect::<Result<Vec<_>>>()?;
            let sources = sources.clone();
            Some(moda_text_draw::text_draw::TextPaintSources {
                material_image_count: count,
                units,
                bitmap_library: Some(Arc::new(move |units| {
                    Ok(PathProgramSource::bitmap_source(&sources, units).bitmap_library()?.replace("@group(3)", "@group(1)"))
                })),
            })
        } else { None };
        if let Some((layout, _)) = &p.layout {
            self.text.set_programs(text_sources, layout, p.inputs.as_ref().map(|(_, group)| group));
        }
        let changed = |binding: &moda_text::ops::PathProgram| {
            let unit = binding.unit as usize;
            if code && !p_source_unchanged(binding.unit,&previous,sources) { return true; }
            let Some(source) = sources.get(unit) else { return true };
            let clock = binding.clock as usize;
            if source.time && p.words.get(clock) != words.get(clock) { return true; }
            let base = binding.inputs as usize;
            if source.input_words.iter().any(|&off| p.words.get(base+off as usize) != words.get(base+off as usize)) { return true; }
            image_change && source.image_inputs.iter().any(|&(mask,bit,offset)| {
                if words.get(base+mask as usize).is_none_or(|word| word & bit == 0) { return false; }
                words.get(base+offset as usize).is_some_and(|slot| {
                    old_images.get(*slot as usize).map(ImageSlot::revision) != images.get(*slot as usize).map(ImageSlot::revision)
                })
            })
        };
        self.text.invalidate_bitmaps(&changed);
        let changed_text = |chunks: &super::TextChunks| chunks.chunks.iter().any(|c| c.bitmap_bindings.iter().any(&changed));
        if self.retained_text.borrow().as_ref().is_some_and(|carry| resize || code || changed_text(&carry.text)) {
            self.retained_text.borrow_mut().take();
        }
        if resize || code || self.prepared_frame.borrow().as_ref().is_some_and(|p| changed_text(&p.text)) {
            self.prepared_frame.borrow_mut().take();
        }
        // The recorded draw owns its old texture bindings. Re-record just the
        // commands on the next look, preserving the resident geometry and text.
        if image_change {
            if let Some(bundle) = self.prepared_frame.borrow().as_ref()
                .and_then(|frame| frame.gpu.lock().unwrap().bundle.take()) {
                self.defer_drop(Box::new(bundle));
            }
        }
        p.words.clear();
        p.words.extend_from_slice(words);
        Ok(true)
    }

    pub fn clear_path_errors(&self) {
        if let Some(errors) = &self.path_programs.borrow().errors {
            self.gpu.queue.write_buffer(errors, 0, &[0; 4]);
        }
    }

    pub(super) fn mask_coverage(&self, masks: &[crate::seams::MaskPlan], samples: u32) -> Result<Option<MaskCoverage>> {
        if self.path_programs.borrow().sources.is_empty() { return Ok(None); }
        let mut positions = Vec::new();
        let mut bands = Vec::new();
        let mut coords = Vec::new();
        let mut records = Vec::new();
        let mut models = Vec::new();
        let mut draws = Vec::new();
        for mask in masks {
            for draw in mask.draws.iter() {
                let crate::seams::MaskPaint::Program { body, stroke_uv, .. } = &draw.paint else { continue };
                if draw.count == 0 { continue; }
                self.prepare_path_program(body.binding.unit, samples, BlendMode::Normal, false, body.stroke)?;
                let first = draw.first as usize * 2;
                let count = draw.count as usize;
                draws.push((body.binding.unit, bands.len() as u32, draw.count, body.stroke));
                positions.extend_from_slice(&mask.positions[first..first + 2 * count]);
                bands.resize(bands.len() + count, u32::from(body.stroke) as f32);
                if stroke_uv.is_empty() {
                    coords.resize(positions.len(), 0.);
                } else {
                    anyhow::ensure!(stroke_uv.len() == 2 * count, "missing programmed stroke coordinates");
                    coords.extend_from_slice(stroke_uv);
                }
                let mut record = body.record(1., 1., 0.5, [0.; 4]);
                // This placement already contains the mask's full canvas transform.
                record.slot = u32::MAX;
                records.push(record);
                models.push(mask.model_matrix);
            }
        }
        if draws.is_empty() { return Ok(None); }
        let streams = self.upload_vertex_streams(
            [
                "Mask paint positions",
                "Mask paint bands",
                "Mask paint stroke coordinates",
            ],
            [&positions, &bands, &coords],
        );
        let group = self.solid_group(
            ("Mask paint records", "Mask paint placement"),
            &records,
            &models,
        );
        Ok(Some(MaskCoverage {
            streams,
            group,
            draws,
        }))
    }

    pub(super) fn mask_programs(&self, masks: &[crate::seams::MaskPlan], picture_projection: [f32; 4], revisions: Vec<Option<u64>>) -> Result<crate::effects::mask::MaskPrograms> {
        let mut p = self.path_programs.borrow_mut();
        for mask in masks {
            let has_stencil = mask.stroke_stencil();
            for draw in mask.draws.iter() {
                let crate::seams::MaskPaint::Program { body, .. } = &draw.paint else { continue };
                let unit = body.binding.unit;
                let uv = body.stroke && body.binding.stroke_uv;
                let modes: &[Option<StrokeStencil>] = if draw.stroke_once {
                    &[Some(StrokeStencil::Paint), Some(StrokeStencil::Reset)]
                } else if has_stencil {
                    &[Some(StrokeStencil::Disabled)]
                } else {
                    &[None]
                };
                for &mode in modes {
                    let key = (unit, uv, mode);
                    if !p.mask_pipelines.contains_key(&key) {
                        let source = p.sources.get(unit as usize).context("missing mask paint unit")?;
                        // Mask globals and three material buffers, plus coverage and ancestor textures.
                        moda_text_draw::device::PaintFragment { textures: 2, buffers: 4 }
                            .check(&self.gpu.device, u32::try_from(p.images.len())?, "mask material paint")?;
                        let pipe = crate::effects::mask::coverage_pipeline(
                            &self.gpu.device, self.working.as_ref(), Some((source, uv, &p.layout.as_ref().context("missing paint layout")?.0)), mode,
                            self.gpu.sample_counts.masks().for_pass(has_stencil),
                        )?;
                        Arc::make_mut(&mut p.mask_pipelines).insert(key, pipe);
                    }
                }
            }
        }
        Ok(crate::effects::mask::MaskPrograms {
            picture_projection, coverage_projection: [0.; 4], revisions, pipelines: p.mask_pipelines.clone(),
            inputs: p.inputs.as_ref().map(|i| i.1.clone()),
        })
    }

    pub(super) fn prepare_path_program(
        &self,
        unit: u32,
        samples: u32,
        blend: BlendMode,
        stencil: bool,
        stroke: bool,
    ) -> Result<()> {
        let mut p = self.path_programs.borrow_mut();
        if !p.modules.contains_key(&unit) {
            let source = p
                .sources
                .get(unit as usize)
                .ok_or_else(|| anyhow!("path paint unit {unit} missing"))?;
            let module = self
                .gpu
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Path paint"),
                    source: wgpu::ShaderSource::Wgsl(source.body_module().into()),
                });
            p.modules.insert(unit, module);
        }
        let check_key = (unit, samples, stroke);
        if !p.coverage.contains_key(&check_key) {
            let (module, mode) = if stroke {
                ("path-stroke-coverage", StrokeStencil::Paint)
            } else {
                ("path-paint-coverage", StrokeStencil::Disabled)
            };
            let check = Self::create_path_pipeline(&self.gpu.device, &p.modules[&unit],
                &p.layout.as_ref().context("missing paint layout")?.1, module, 1, samples, BlendMode::Normal,
                self.frame_format, mode, moda_text_draw::device::PipelineCreation::Required)?;
            Arc::make_mut(&mut p.coverage).insert(check_key, check);
        }
        for (blend, stencil) in StrokeStencil::variants(blend, stencil) {
            let key = (unit, samples, blend, stencil);
            if p.pipelines.contains_key(&key) {
                continue;
            }
            if std::env::var_os("MODA_PIPELINE_STATS").is_some() {
                let _ = writeln!(std::io::stderr(), "canvas path pipeline unit {unit}, samples {samples}, blend {blend:?}, stencil {stencil:?}");
            }
            let pipeline = Self::create_path_pipeline(
                &self.gpu.device, &p.modules[&unit],
                &p.layout.as_ref().context("missing paint layout")?.1, "path-gradient", 1, samples,
                blend.fixed_function(), self.frame_format, stencil, moda_text_draw::device::PipelineCreation::Required,
            )?;
            Arc::make_mut(&mut p.pipelines).insert(key, pipeline);
        }
        Ok(())
    }
}

fn p_source_unchanged(unit: u32, previous: &[PathProgramSource], current: &[PathProgramSource]) -> bool {
    current
        .get(unit as usize)
        .is_some_and(|s| Some(s) == previous.get(unit as usize))
}

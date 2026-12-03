//! Read evaluated implicit fields directly from the pages consumed by the draw.
use crate::{InstalledScene, Renderer};
use anyhow::{Context, Result, ensure};
use std::sync::mpsc;

pub(crate) fn scalar_type(element: vork_scene::BufferType) -> vork_take::Scalar {
    use vork_scene::BufferType::*;
    match element {
        I32 | Ivec2 | Ivec3 | Ivec4 => vork_take::Scalar::I32,
        U32 | Uvec2 | Uvec3 | Uvec4 => vork_take::Scalar::U32,
        F32 | Vec2 | Vec3 | Vec4 | Mat4 => vork_take::Scalar::F32,
    }
}

pub(crate) fn triangle_indices(
    geometry: &vork_scene::v2::Geometry,
    buffers: &crate::buffers::SceneBuffers,
) -> Result<std::sync::Arc<Vec<u32>>> {
    if let Some(name) = &geometry.indices {
        Ok(buffers.data[name].words.clone())
    } else {
        let count = u32::try_from(buffers.data[&geometry.attributes["POSITION"]].count())?;
        Ok(std::sync::Arc::new((0..count).collect()))
    }
}

impl Renderer {
    pub fn publish_take(
        &self,
        scene_path: &std::path::Path,
        output: &std::path::Path,
    ) -> Result<String> {
        let mut scene = crate::load_scene_document(scene_path)?;
        let profile = vork_scene::Profile::load("std/path")?;
        scene.apply_settings(profile.resolve(&Default::default())?, &profile.name)?;
        let base = scene_path.parent().unwrap_or(std::path::Path::new("."));
        let options = crate::InstallOptions {
            simulation_outputs_only: true,
            ..Default::default()
        };
        self.install_with_options(scene, base, options)?
            .publish_take(self, output)
    }
}

pub struct PendingField {
    staging: wgpu::Buffer,
    ready: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
    submission: wgpu::SubmissionIndex,
    field_bytes: usize,
    status_messages: Vec<String>,
    pub dimensions: [u32; 3],
    /// Column-major transform from integer voxel centres to world space.
    pub grid_to_world: [f64; 16],
}

impl InstalledScene {
    /// Stage a field at an exact producer request. Later seeks can be submitted
    /// before the caller collects these bytes.
    pub fn stage_take_field(
        &mut self,
        renderer: &Renderer,
        node: &str,
        time: vork_time::Time,
    ) -> Result<PendingField> {
        let mut placements = self.draws.iter().filter_map(|draw| {
            let root = &self.roots[draw.object as usize];
            let field = draw.implicit.as_ref()?;
            (self.nodes[root.node].node.name == node).then_some((root, field, &draw.instances))
        });
        let (root, field, instances) = placements
            .next()
            .with_context(|| format!("no installed implicit field on node {node:?}"))?;
        ensure!(
            placements.next().is_none() && instances.len() == 1,
            "take field {node:?} has multiple placements"
        );
        let request = vork_time::Request::Exact(vork_time::exact::Germ::point(time.exact()));
        let mut samples = self.animation.samples();
        let mut nodes = crate::values::sample_storage(&self.nodes);
        let mut worlds: Vec<_> = self.nodes.iter().map(|n| n.world).collect();
        crate::values::sample_pose_inputs(
            &self.nodes,
            &self.assets,
            &self.animation,
            &self.targets,
            &request,
            &mut samples,
            &mut nodes,
            &mut worlds,
        )?;
        let world = root.world(&worlds).as_dmat4();
        let step = glam::DVec3::from_array(field.dims.map(|d| 2. / f64::from(d)));
        let local = glam::DMat4::from_translation(step * 0.5 - glam::DVec3::ONE)
            * glam::DMat4::from_scale(step);
        let grid_to_world = (world * local).to_cols_array();
        let bytes = field
            .dims
            .into_iter()
            .try_fold(4u64, |n, d| n.checked_mul(d.into()))
            .context("field byte size overflow")?;
        let size = bytes
            .checked_add(4 * field.statuses.len() as u64)
            .context("field staging size overflow")?;
        ensure!(
            size <= renderer.device.limits().max_buffer_size,
            "field exceeds GPU staging buffer limit"
        );
        let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("take field and solver receipts"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = renderer.device.create_command_encoder(&Default::default());
        advance(renderer, self.compute.as_ref(), &mut encoder, request)?;
        for (page, span) in &field.spans {
            encoder.copy_buffer_to_buffer(
                page,
                u64::from(span.offset) * 4,
                &staging,
                u64::from(span.first) * 4,
                u64::from(span.count) * 4,
            );
        }
        let mut status_messages = Vec::with_capacity(field.statuses.len());
        for (i, (message, page, offset)) in field.statuses.iter().enumerate() {
            encoder.copy_buffer_to_buffer(page, *offset, &staging, bytes + i as u64 * 4, 4);
            status_messages.push(message.clone());
        }
        let (tx, ready) = mpsc::channel();
        encoder.map_buffer_on_submit(&staging, wgpu::MapMode::Read, .., move |value| {
            let _ = tx.send(value);
        });
        let submission = renderer.queue.submit([encoder.finish()]);
        Ok(PendingField {
            staging,
            ready,
            submission,
            field_bytes: bytes.try_into()?,
            status_messages,
            dimensions: field.dims,
            grid_to_world,
        })
    }
}

fn advance(
    renderer: &Renderer,
    compute: Option<&crate::compute::Compute>,
    encoder: &mut wgpu::CommandEncoder,
    request: vork_time::Request,
) -> Result<()> {
    let mut cursor = compute.map(|c| c.cursor.lock().unwrap());
    if let (Some(compute), Some(cursor)) = (compute, cursor.as_mut()) {
        compute.advance_with(encoder, cursor, request, |encoder| {
            let batch = std::mem::replace(
                encoder,
                renderer.device.create_command_encoder(&Default::default()),
            );
            renderer.queue.submit([batch.finish()]);
        })?;
    }
    Ok(())
}

impl PendingField {
    /// Return packed little-endian f32 values, x contiguous, after checking
    /// the solver's receipts from the same submission.
    pub fn collect(self, renderer: &Renderer) -> Result<Vec<u8>> {
        renderer.wait(Some(self.submission))?;
        self.ready.recv()??;
        let mapped = self.staging.get_mapped_range(..);
        for (message, word) in self
            .status_messages
            .iter()
            .zip(mapped[self.field_bytes..].chunks_exact(4))
        {
            let status = u32::from_le_bytes(word.try_into()?);
            ensure!(status == 0, "{message} (code {status})");
        }
        Ok(mapped[..self.field_bytes].to_vec())
    }
}

impl InstalledScene {
    /// Publish the displayed implicit fields over the installed output clock.
    fn publish_take(&mut self, renderer: &Renderer, path: &std::path::Path) -> Result<String> {
        use vork_take::{Array, PublicationQueue, Scalar, Snapshot, Topology};
        let fields: std::collections::BTreeSet<_> = self
            .draws
            .iter()
            .filter(|draw| draw.implicit.is_some())
            .map(|draw| {
                self.nodes[self.roots[draw.object as usize].node]
                    .node
                    .name
                    .clone()
            })
            .collect();
        let mut streams = std::collections::BTreeMap::new();
        for (index, draw) in self
            .draws
            .iter()
            .enumerate()
            .filter(|(_, draw)| draw.computed)
        {
            let root = &self.roots[draw.object as usize];
            let node = &self.nodes[root.node].node;
            let vork_scene::NodeKind::Mesh { geometry, .. } = &node.kind else {
                continue;
            };
            let g = &self.scene.geometry[geometry];
            if !matches!(
                g.topology,
                vork_scene::Topology::Points | vork_scene::Topology::Triangles
            ) {
                continue;
            }
            ensure!(
                draw.deform.is_none()
                    && draw.displacement.is_none()
                    && g.subdivision.is_none()
                    && g.face_vertex_counts.is_none(),
                "take output {} requires post-compute geometry evaluation",
                node.name
            );
            if let Some((_, instance)) =
                streams.insert(node.name.clone(), (index, root.instance_index))
            {
                ensure!(
                    instance == root.instance_index,
                    "take output {} has multiple instance clocks",
                    node.name
                );
            }
        }
        ensure!(
            !fields.is_empty() || !streams.is_empty(),
            "scene has no evaluated fields, triangles or points to publish"
        );
        let rate = self.render.fps;
        let frames = crate::shot::clip_frame_count(&self.render)?;
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|e| anyhow::anyhow!("create take generation: {e}"))?;
        let generation = format!("{:032x}", u128::from_le_bytes(random));
        let directory = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."));
        let writer = PublicationQueue::new(directory, generation.clone(), 2)?;
        let mut times = std::collections::BTreeSet::new();
        let mut samples = self.animation.samples();
        for frame in 0..frames {
            let nominal = vork_time::Request::Frame(frame.try_into()?, rate);
            let instant = nominal.exact()?;
            let insert = |at: &vork_time::exact::Rational,
                          times: &mut std::collections::BTreeSet<_>|
             -> Result<()> {
                times.insert(vork_time::Time::new(
                    at.numer().try_into()?,
                    at.denom().try_into()?,
                )?);
                Ok(())
            };
            insert(instant.value(), &mut times)?;
            self.animation
                .sample_shutter(nominal.numeric()?, &mut samples, &self.render);
            let shutter = samples
                .render
                .as_ref()
                .unwrap_or(&self.render)
                .motion_blur
                .as_ref();
            if let Some(blur) = shutter.filter(|s| s.shutter > 0.) {
                let width = vork_time::exact::ieee(blur.shutter)? / rate.exact();
                for position in [-0.5, 0.5] {
                    let offset =
                        vork_time::exact::ieee(position + blur.position.offset())? * &width;
                    let endpoint = (instant.value() + offset).max(Default::default());
                    let endpoint = self.animation.clamp_camera_request(
                        &instant,
                        &vork_time::exact::Germ::point(endpoint),
                        self.camera,
                    )?;
                    insert(endpoint.value(), &mut times)?;
                }
            }
        }
        for time in times {
            let mut pending = Vec::with_capacity(fields.len());
            for node in &fields {
                pending.push((node, self.stage_take_field(renderer, node, time)?));
            }
            for (node, (draw, _)) in &streams {
                let snapshot = self.take_geometry_columns(renderer, *draw, time)?;
                writer.enqueue(node.clone(), snapshot)?;
            }
            for (node, field) in pending {
                let topology = Topology::Grid {
                    dimensions: field.dimensions,
                    grid_to_world: field.grid_to_world,
                };
                let bytes = field.collect(renderer)?;
                let array = Array {
                    scalar: Scalar::F32,
                    components: 1,
                    count: (bytes.len() / 4) as u64,
                    semantic: "phi".into(),
                };
                writer.enqueue(
                    node.clone(),
                    Snapshot {
                        time,
                        topology,
                        arrays: vec![(array, bytes)],
                    },
                )?;
            }
        }
        writer.publish(path)?;
        Ok(generation)
    }
}

impl InstalledScene {
    fn take_geometry_columns(
        &self,
        renderer: &Renderer,
        index: usize,
        time: vork_time::Time,
    ) -> Result<vork_take::Snapshot> {
        use vork_take::{Array, Snapshot, Topology};
        let draw = &self.draws[index];
        let node = &self.nodes[self.roots[draw.object as usize].node].node;
        let vork_scene::NodeKind::Mesh { geometry, .. } = &node.kind else {
            anyhow::bail!("expected geometry on {}", node.name);
        };
        let g = &self.scene.geometry[geometry];
        let compute = self.compute.as_ref().context("geometry producer missing")?;
        let buffers = compute
            .geometry_buffers(draw.object)
            .context("geometry columns missing")?;
        let mut encoder = renderer.device.create_command_encoder(&Default::default());
        advance(
            renderer,
            Some(compute),
            &mut encoder,
            vork_time::Request::Exact(vork_time::exact::Germ::point(time.exact())),
        )?;
        let mut columns = Vec::new();
        let mut size = 0;
        for (semantic, name) in g.take_columns()
            .chain(g.count.iter().map(|n| ("count", n)))
            .chain(g.status.iter().map(|s| ("status", &s.buffer)))
        {
            let binding = buffers
                .bindings
                .get(name)
                .with_context(|| format!("missing geometry column {name}"))?;
            let scalar = scalar_type(self.scene.buffers[name].element_type);
            columns.push((semantic, binding, scalar, size));
            size += u64::from(binding.count) * u64::from(binding.width) * 4;
        }
        ensure!(
            size > 0 && size <= renderer.device.limits().max_buffer_size,
            "invalid geometry staging size {size}"
        );
        let staging = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("take geometry columns and live count"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        for (_, binding, _, start) in &columns {
            let stride = u64::from(binding.width) * 4;
            for span in &binding.spans {
                encoder.copy_buffer_to_buffer(
                    &buffers.storage[span.page as usize],
                    u64::from(span.offset) * 4,
                    &staging,
                    start + u64::from(span.first) * stride,
                    u64::from(span.count) * stride,
                );
            }
        }
        let (tx, ready) = mpsc::channel();
        encoder.map_buffer_on_submit(&staging, wgpu::MapMode::Read, .., move |r| {
            let _ = tx.send(r);
        });
        let submission = renderer.queue.submit([encoder.finish()]);
        renderer.wait(Some(submission))?;
        ready.recv()??;
        let mapped = staging.get_mapped_range(..);
        let mut live = buffers.bindings[&g.attributes["POSITION"]].count;
        for (semantic, _, _, start) in &columns {
            if *semantic == "count" || *semantic == "status" {
                let offset = usize::try_from(*start)?;
                let word = u32::from_le_bytes(mapped[offset..offset + 4].try_into()?);
                if *semantic == "count" {
                    live = word;
                } else {
                    ensure!(
                        word == 0,
                        "{}: {} ({word})",
                        node.name,
                        g.status.as_ref().unwrap().message
                    );
                }
            }
        }
        let mut arrays = Vec::new();
        for (semantic, binding, scalar, start) in columns {
            if semantic == "count" || semantic == "status" {
                continue;
            }
            ensure!(
                live <= binding.count,
                "{} live elements exceed {semantic} capacity",
                node.name
            );
            let end = start + u64::from(live) * u64::from(binding.width) * 4;
            let data = mapped[usize::try_from(start)?..usize::try_from(end)?].to_vec();
            arrays.push((
                Array {
                    scalar,
                    components: binding.width.try_into()?,
                    count: live.into(),
                    semantic: semantic.into(),
                },
                data,
            ));
        }
        let topology = if matches!(g.topology, vork_scene::Topology::Triangles) {
            let indices = &self.take_indices[geometry];
            arrays.push((
                Array {
                    scalar: vork_take::Scalar::U32,
                    components: 1,
                    count: indices.len().try_into()?,
                    semantic: "indices".into(),
                },
                indices.iter().flat_map(|word| word.to_le_bytes()).collect(),
            ));
            Topology::Triangles
        } else {
            Topology::Points
        };
        Ok(Snapshot {
            time,
            topology,
            arrays,
        })
    }
}

//! A take is an evaluated producer. The same typed storage feeds implicit
//! acceleration, point gathering and historical shutter poses.
use crate::{
    animation,
    buffers::ProgramBuffers,
    compute::Cursor,
    install::{Draw, EvalNode, MeshRoot},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, Mutex},
};
use vork_scene::{BufferType, NodeKind, Scene, Topology};
use vork_take::{Playback, Snapshot};
use vork_time::{Request, Time, exact::Germ};

/// Point gathering and its history already consume a named count. Give a
/// count-less playback destination the same installed storage as counted points.
pub(crate) fn prepare_counts(scene: &mut Scene) {
    if !scene.geometry.values().any(|g| g.take.is_some() && g.count.is_none() && matches!(g.topology, Topology::Points)) { return; }
    let fields = scene.fields_mut();
    for (name, geometry) in &mut fields.geometry {
        if geometry.take.is_none() || !matches!(geometry.topology, Topology::Points)
            || geometry.count.is_some() {
            continue;
        }
        let mut count = format!("{name} take count");
        while fields.buffers.contains_key(&count) { count.push('_'); }
        fields.buffers.insert(count.clone(), vork_scene::Buffer {
            element_type: BufferType::U32, data: Some(vec![0.into()]),
            file: None, grid: None, dims: None, offset: 0, count: None,
        });
        geometry.count = Some(count);
    }
}

struct Target {
    name: String,
    element: BufferType,
    capacity: u32,
    pages: Vec<(wgpu::Buffer, crate::buffers::AttributeSpan)>,
}
impl Target {
    fn upload(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        bytes: &[u8],
        count: u64,
    ) -> Result<()> {
        let stride = self.element.width() as u64 * 4;
        ensure!(
            count <= self.capacity.into() && count * stride == bytes.len() as u64,
            "take count or stride differs from buffer {}",
            self.name
        );
        if count == 0 {
            return Ok(());
        }
        let staging = crate::init(device, "take upload", bytes, wgpu::BufferUsages::COPY_SRC);
        for (page, span) in &self.pages {
            let n = count
                .saturating_sub(span.first.into())
                .min(span.count.into());
            if n > 0 {
                encoder.copy_buffer_to_buffer(
                    &staging,
                    u64::from(span.first) * stride,
                    page,
                    u64::from(span.offset) * 4,
                    n * stride,
                );
            }
        }
        Ok(())
    }
}

/// The command buffer owns a pending write until submission or discard. A
/// subsequent encoder may only reuse a pose known to be on the queue.
#[derive(Default)]
struct Residency {
    submitted: Option<Time>,
    pending: usize,
}

struct PendingUpload(Arc<Mutex<Residency>>);

impl PendingUpload {
    fn record(residency: &Arc<Mutex<Residency>>, encoder: &wgpu::CommandEncoder, time: Time) {
        residency.lock().unwrap().pending += 1;
        let pending = Self(residency.clone());
        encoder.on_submitted(move |_| pending.submit(time));
    }

    fn submit(self, time: Time) {
        self.0.lock().unwrap().submitted = Some(time);
    }
}

impl Drop for PendingUpload {
    fn drop(&mut self) {
        self.0.lock().unwrap().pending -= 1;
    }
}

struct Output {
    node: usize,
    name: String,
    reader: Mutex<Playback>,
    columns: BTreeMap<String, Target>,
    count: Option<Target>,
    dims: Option<[u32; 3]>,
    indices: Option<Arc<Vec<u32>>>,
    residency: Arc<Mutex<Residency>>,
}

pub(crate) struct Takes {
    animation: Arc<animation::Plan>,
    outputs: Vec<Output>,
    names: BTreeSet<String>,
    pub canonical_inputs: bool,
}
impl Takes {
    pub fn install(
        scene: &Scene,
        base: &Path,
        buffer_data: &crate::buffers::SceneBuffers,
        nodes: &[EvalNode],
        roots: &[MeshRoot],
        draws: &[Draw],
        buffers: &ProgramBuffers,
        animation: Arc<animation::Plan>,
    ) -> Result<Option<Self>> {
        let mut outputs = Vec::new();
        let mut names = BTreeSet::new();
        for draw in draws {
            let root = &roots[draw.object as usize];
            let NodeKind::Mesh { geometry, .. } = &nodes[root.node].node.kind else {
                continue;
            };
            let Some(g) = scene.geometry.get(geometry) else {
                continue;
            };
            let Some(path) = &g.take else {
                continue;
            };
            if outputs.iter().any(|o: &Output| o.node == root.node) {
                continue;
            }
            let mut target = |name: &String| -> Result<Target> {
                ensure!(
                    names.insert(name.clone()),
                    "take playback destinations must be distinct: {name}"
                );
                let binding = buffers
                    .bindings
                    .get(name)
                    .with_context(|| format!("missing GPU destination {name}"))?;
                let pages = binding
                    .spans
                    .iter()
                    .map(|s| (buffers.storage[s.page as usize].clone(), s.clone()))
                    .collect();
                Ok(Target {
                    name: name.clone(),
                    element: scene.buffers[name].element_type,
                    capacity: binding.count,
                    pages,
                })
            };
            let columns = g.take_columns()
                .map(|(semantic, name)| Ok((semantic.to_owned(), target(name)?)))
                .collect::<Result<_>>()?;
            let dims = if matches!(g.topology, Topology::Implicit) {
                scene.buffers[g.attributes.values().next().unwrap()].dims
            } else {
                None
            };
            let count = g.count.as_ref().map(target).transpose()?;
            let reader = Playback::open(
                &base.join(path),
                g.generation.as_deref().context("take generation")?,
            )?;
            let name = g.output.clone().context("take output")?;
            reader.held_time(&name, &Germ::point(Time::ZERO.exact()))?;
            outputs.push(Output {
                node: root.node,
                name,
                reader: Mutex::new(reader),
                columns,
                count,
                dims,
                indices: matches!(g.topology, Topology::Triangles)
                    .then(|| crate::take_capture::triangle_indices(g, buffer_data))
                    .transpose()?,
                residency: Default::default(),
            });
        }
        let canonical_inputs = scene.compute_materials().any(|(_, material, _)| {
            material.buffer_inputs().any(|(_, buffer)| names.contains(buffer))
                || material.inputs.values().any(|input| matches!(input, vork_scene::Input::Geometry(binding)
                    if outputs.iter().any(|o| nodes[o.node].node.name == binding.geometry)))
        });
        Ok((!outputs.is_empty()).then_some(Self {
            canonical_inputs,
            animation,
            outputs,
            names,
        }))
    }

    pub fn varies(&self, names: &BTreeSet<String>) -> bool {
        !self.names.is_disjoint(names)
    }

    pub fn publish_sources(&self, cursor: &mut Cursor) {
        for name in &self.names {
            cursor.publish_source(name);
        }
    }

    fn visit(
        &self,
        time: &Request,
        mut visit: impl FnMut(&Output, &Germ) -> Result<()>,
    ) -> Result<()> {
        let mut samples = self.animation.samples();
        self.animation
            .sample_request_into(time.numeric()?, time, &mut samples)?;
        let scene = time.exact()?;
        for output in &self.outputs {
            if let Some(at) = self.animation.local_instant(&samples, output.node, &scene) {
                visit(output, &at)?;
            }
        }
        Ok(())
    }
    pub fn append_key(&self, time: &Request, key: &mut Vec<u8>) -> Result<()> {
        self.visit(time, |o, at| {
            key.extend_from_slice(&(o.node as u64).to_le_bytes());
            key.extend_from_slice(
                &o.reader
                    .lock()
                    .unwrap()
                    .held_time(&o.name, at)?
                    .to_le_bytes(),
            );
            Ok(())
        })
    }
    pub fn upload(
        &self,
        time: &Request,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        cursor: &mut Cursor,
    ) -> Result<()> {
        self.visit(time, |o, at| {
            let mut reader = o.reader.lock().unwrap();
            let held = reader.held_time(&o.name, at)?;
            {
                let residency = o.residency.lock().unwrap();
                if residency.pending == 0 && residency.submitted == Some(held) { return Ok(()); }
            }
            let Snapshot {
                time,
                topology,
                arrays,
            } = reader.read(&o.name, at)?;
            match (topology, o.dims, &o.indices) {
                (vork_take::Topology::Grid { dimensions, .. }, Some(d), None) => ensure!(
                    dimensions == d,
                    "take grid dimensions differ for {}",
                    o.name
                ),
                (vork_take::Topology::Points, None, None)
                | (vork_take::Topology::Triangles, None, Some(_)) => {}
                _ => anyhow::bail!("take topology differs for {}", o.name),
            }
            let live = arrays
                .iter()
                .find(|(column, _)| column.semantic != "indices")
                .context("empty take sample")?
                .0
                .count;
            ensure!(
                arrays.len() == o.columns.len() + usize::from(o.indices.is_some()),
                "take column count differs for {}",
                o.name
            );
            let mut seen = BTreeSet::new();
            for (array, bytes) in arrays {
                if array.semantic == "indices" {
                    let indices = o
                        .indices
                        .as_ref()
                        .context("unexpected take triangle indices")?;
                    ensure!(
                        seen.insert(array.semantic)
                            && array.scalar == vork_take::Scalar::U32
                            && array.components == 1
                            && array.count == indices.len() as u64
                            && bytes
                                .chunks_exact(4)
                                .zip(indices.iter())
                                .all(|(b, &index)| b == index.to_le_bytes()),
                        "take index topology differs from installed mesh {}",
                        o.name
                    );
                    continue;
                }
                ensure!(
                    array.count == live && seen.insert(array.semantic.clone()),
                    "inconsistent take columns"
                );
                // The implicit surface consumes its sole scalar grid by role,
                // including when the destination gives that grid another name.
                let target = if o.dims.is_some() {
                    o.columns.values().next()
                } else {
                    o.columns.get(&array.semantic)
                }.context("unknown take attribute")?;
                let scalar = crate::take_capture::scalar_type(target.element);
                ensure!(
                    array.scalar == scalar
                        && usize::from(array.components) == target.element.width(),
                    "take type differs for {}",
                    target.name
                );
                if o.dims.is_some() || o.indices.is_some() {
                    ensure!(
                        live == u64::from(target.capacity),
                        "incomplete take geometry"
                    );
                }
                target.upload(device, encoder, &bytes, live)?;
                cursor.publish_source(&target.name);
            }
            if let Some(target) = &o.count {
                target.upload(device, encoder, &u32::try_from(live)?.to_le_bytes(), 1)?;
                cursor.publish_source(&target.name);
            }
            PendingUpload::record(&o.residency, encoder, time);
            Ok(())
        })
    }
}

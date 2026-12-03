//! Install-time subdivision stencils and CPU evaluation after live deformation.
//! Static meshes finish here. Animated output uses the existing two-pose morph
//! stream, dirty uploads and deformation dispatch; no new pass or shader.
use crate::*;
use ::vork_scene::v2;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};
use vork_mesh::Plan;
use crate::geometry_topology::{AttributeDomain, Connectivity, RowMap, Topology, Transition};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Refinement {
    pub(crate) plan: Plan,
    pub(crate) positions: Vec<[f32; 3]>,
    input_indices: Vec<u32>,
    input_faces: Option<Vec<u32>>,
    /// Stable source identities stay separate from weighted output rows.
    input_vertex_ids: Vec<u64>,
    uv: Vec<[f32; 2]>,
}
impl Refinement {
    pub(crate) fn topology(&self) -> Transition<'_> {
        Transition {
            input: Topology { vertices: self.positions.len(), connectivity: self.input_faces.as_ref().map_or(
                Connectivity::Triangles(&self.input_indices), |counts| Connectivity::Polygons { indices: &self.input_indices, counts }) },
            output: Topology { vertices: self.plan.stencils.len(), connectivity: Connectivity::Triangles(&self.plan.indices) },
            vertices: RowMap::Stencils(&self.plan), primitives: RowMap::Indexed(&self.plan.primitive_ids), corners: None,
            source_vertex_ids: &self.input_vertex_ids,
        }
    }
    fn validate_topology(&self) -> Result<()> {
        self.topology().validate()
    }
    fn vertex_attribute<const N: usize>(&self, values: &[[f32;N]]) -> Vec<[f32;N]> {
        self.topology().remap(AttributeDomain::Vertex,values).expect("validated subdivision vertex domain").into_owned()
    }
    pub(crate) fn evaluate(&self, cage: &[[f32; 3]]) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
        let positions = self.vertex_attribute(cage);
        let normals = self.plan.normals(&positions);
        (positions, normals)
    }
}
#[derive(Serialize, Deserialize)]
struct Baked {
    refinement: Refinement,
    geometry: crate::geometry::Geometry,
}

// Without provenance, pair compatible, oppositely wound boundary edges by position.
// Source IDs, when available, distinguish overlapping independent boundaries.
fn seam_vertices(
    vertices: &[Vertex],
    source_ids: &[u64],
    indices: &[u32],
    sizes: Option<&[u32]>,
    same_attributes: impl Fn(usize, usize) -> bool,
) -> Option<Vec<u32>> {
    let key = |i: u32| (source_ids.get(i as usize).copied(), crate::geometry::weld_key(vertices[i as usize].POSITION));
    // Most cages have no duplicate control positions. Skip the larger edge tables.
    {
        let mut seen = std::collections::HashSet::with_capacity(vertices.len());
        if (0..vertices.len() as u32).all(|i| seen.insert(key(i))) {
            return None;
        }
    }
    let mut edges = HashMap::new();
    let face_sizes = sizes.map_or_else(|| vec![3; indices.len() / 3], Vec::from);
    let mut offset = 0;
    for size in face_sizes {
        let face = &indices[offset..offset + size as usize];
        offset += size as usize;
        for (&a, &b) in face.iter().zip(face.iter().cycle().skip(1)) {
            edges
                .entry((a.min(b), a.max(b)))
                .and_modify(|(_, count)| *count += 1)
                .or_insert(((a, b), 1usize));
        }
    }
    let mut boundary = HashMap::new();
    for ((a, b), count) in edges.into_values() {
        if count == 1 {
            let (p, q) = (key(a), key(b));
            if p != q {
                boundary
                    .entry((p.min(q), p.max(q)))
                    .or_insert_with(Vec::new)
                    .push((a, b));
            }
        }
    }
    fn root(parents: &mut [u32], mut i: u32) -> u32 {
        while parents[i as usize] != i {
            parents[i as usize] = parents[parents[i as usize] as usize];
            i = parents[i as usize];
        }
        i
    }
    let mut parents: Vec<_> = (0..vertices.len() as u32).collect();
    let mut joined = false;
    for edges in boundary.into_values() {
        let [(a, b), (c, d)] = edges.as_slice() else {
            continue;
        };
        if key(*a) != key(*d)
            || key(*b) != key(*c)
            || !same_attributes(*a as usize, *d as usize)
            || !same_attributes(*b as usize, *c as usize)
        {
            continue;
        }
        for (i, j) in [(*a, *d), (*b, *c)] {
            let i = root(&mut parents, i);
            let j = root(&mut parents, j);
            parents[i.max(j) as usize] = i.min(j);
        }
        joined = true;
    }
    joined.then(|| {
        (0..vertices.len() as u32)
            .map(|i| root(&mut parents, i))
            .collect()
    })
}

fn plan_cage(
    geometry: &crate::geometry::Geometry,
    indices: &[u32],
    sizes: Option<&[u32]>,
    creases: &[([u32; 2], f32)],
    levels: u32,
    simple: bool,
    limit: bool,
    same_attributes: impl Fn(usize, usize) -> bool,
) -> Result<(Plan, Vec<Vec<[f32; 2]>>)> {
    let Some(parents) = (geometry.uv_sets != 0 && (geometry.vertex_ids.is_empty() || geometry.vertex_ids.len() == geometry.vertices.len()))
        .then(|| seam_vertices(&geometry.vertices, &geometry.vertex_ids, indices, sizes, same_attributes))
        .flatten()
    else {
        return Ok((
            Plan::new(
                geometry.vertices.len(),
                indices,
                sizes,
                creases,
                levels,
                simple,
                limit,
            )?,
            Vec::new(),
        ));
    };
    let mut representatives = Vec::new();
    let mut dense = vec![0; parents.len()];
    for (i, parent) in parents.iter().copied().enumerate() {
        if parent as usize == i {
            dense[i] = representatives.len() as u32;
            representatives.push(i as u32);
        } else {
            dense[i] = dense[parent as usize];
        }
    }
    let welded: Vec<_> = indices.iter().map(|&i| dense[i as usize]).collect();
    let mut welded_creases = std::collections::BTreeMap::new();
    for &([a, b], sharpness) in creases {
        let (&a, &b) = dense.get(a as usize).zip(dense.get(b as usize))
            .context("invalid crease edge")?;
        let previous = welded_creases.insert([a.min(b), a.max(b)], sharpness);
        ensure!(
            previous.is_none_or(|value| value == sharpness),
            "conflicting crease sharpness across a subdivision UV seam"
        );
    }
    let welded_creases: Vec<_> = welded_creases.into_iter().collect();
    // Coincident UV values share a corner index within their welded vertex.
    // Each texture coordinate set can have a different set of seams.
    let channels: Vec<_> = (0..2)
        .filter(|set| geometry.uv_sets & (1 << set) != 0)
        .map(|set| {
            let mut map = HashMap::new();
            let mut values = Vec::new();
            let corners: Vec<_> = indices
                .iter()
                .map(|&i| {
                    let uv = geometry.vertices[i as usize].texcoord(set);
                    let bits = uv.map(|x| if x == 0. { 0 } else { x.to_bits() });
                    *map.entry((dense[i as usize], bits)).or_insert_with(|| {
                        let index = values.len() as u32;
                        values.push(uv);
                        index
                    })
                })
                .collect();
            (corners, values)
        })
        .collect();
    let uv: Vec<_> = channels
        .iter()
        .map(|(indices, values)| (indices.as_slice(), values.as_slice()))
        .collect();
    let (mut plan, uv) = match Plan::build(
        representatives.len(),
        &welded,
        sizes,
        &welded_creases,
        levels,
        simple,
        limit,
        &uv,
    ) {
        Ok(refined) => refined,
        // A matching boundary pair can also be an intentionally separate surface.
        Err(welded_error) => {
            return Plan::new(
                geometry.vertices.len(),
                indices,
                sizes,
                creases,
                levels,
                simple,
                limit,
            )
            .map(|plan| (plan, Vec::new()))
            .map_err(|_| welded_error);
        }
    };
    for stencil in &mut plan.stencils {
        for (index, _) in stencil {
            *index = representatives[*index as usize];
        }
    }
    Ok((plan, uv))
}

pub(crate) fn control_plan(
    buffers: &crate::buffers::SceneBuffers,
    source: &v2::Geometry,
    geometry: &crate::geometry::Geometry,
    indices: &[u32],
) -> Result<(Plan, Vec<Vec<[f32; 2]>>)> {
    let subdivision = source.subdivision.as_ref().context("missing subdivision settings")?;
    let levels = subdivision.render_levels;
    let simple = matches!(subdivision.subdivision_type, v2::SubdivisionType::Simple);
    let limit = subdivision.use_limit_surface;
    let non_uv: Vec<_> = source
        .attributes
        .iter()
        .filter(|(name, _)| !matches!(name.as_str(), "POSITION" | "TEXCOORD_0" | "TEXCOORD_1"))
        .map(|(_, buffer)| buffer)
        .chain(
            source
                .morphs
                .values()
                .flat_map(|m| std::iter::once(&m.POSITION).chain(m.NORMAL.iter())),
        )
        .map(|name| {
            let data = &buffers.data[name];
            ensure!(
                data.count() == geometry.vertices.len(),
                "subdivision attribute {name:?} must match POSITION"
            );
            Ok((data.width, &data.words))
        })
        .collect::<Result<_>>()?;
    plan_cage(
        geometry,
        indices,
        source.face_vertex_counts.as_deref(),
        &source.crease_edge.iter().map(|e| (e.vertices, e.crease)).collect::<Vec<_>>(),
        levels,
        simple,
        limit,
        |a, b| non_uv.iter().all(|(width, words)| {
            words[a * width..(a + 1) * width] == words[b * width..(b + 1) * width]
        }),
    ).map_err(|error| anyhow::anyhow!(
        "{error:#}. For a UV-split cage that cannot be joined into a manifold surface, subdivide the position triangles before splitting UVs."
    ))
}

pub(crate) fn prepare(
    r: &Renderer,
    buffers: &buffers::SceneBuffers,
    source: &v2::Geometry,
    geometry: crate::geometry::Geometry,
) -> Result<crate::geometry::Geometry> {
    if source
        .subdivision
        .as_ref()
        .is_none_or(|s| s.render_levels == 0)
    {
        return Ok(geometry);
    }
    ensure!(
        source.material_ranges.is_empty(),
        "subdivision requires a single-material cage (no material_ranges)"
    );
    let mut key = blake3::Hasher::new();
    key.update(&serde_json::to_vec(source)?);
    for id in &geometry.vertex_ids { key.update(&id.to_le_bytes()); }
    for name in source
        .attributes
        .values()
        .chain(source.indices.iter())
        .chain(
            source
                .morphs
                .values()
                .flat_map(|m| std::iter::once(&m.POSITION).chain(m.NORMAL.iter())),
        )
    {
        for word in buffers.data[name].words.iter() {
            key.update(&word.to_le_bytes());
        }
    }
    let indices = source
        .indices
        .as_ref()
        .map(|n| buffers.data[n].words.to_vec())
        .unwrap_or_else(|| (0..geometry.vertices.len() as u32).collect());
    let levels = source.subdivision.as_ref().unwrap().render_levels;
    let (vertices, indices_count) = Plan::refined_counts(geometry.vertices.len(), &indices, source.face_vertex_counts.as_deref(), levels)?;
    let limits = r.device.limits();
    // Every output vertex has a float3 position. Other retained streams check
    // their exact byte demands when packing; do not impose a full-Vertex stride
    // on a split position/attribute buffer.
    crate::gpu_memory::storage_binding(&limits, "subdivision positions", vertices * 12, "reduce subdivision level or source mesh size")?;
    ensure!(indices_count*4 <= limits.max_buffer_size,
        crate::gpu_memory::device_limit("subdivision triangle indices", format_args!("{} bytes",indices_count*4), format_args!("max_buffer_size={} bytes",limits.max_buffer_size), "reduce subdivision level or source mesh size"));
    let path = r.disk_cache.path("subdivision", 5, key.finalize());
    if let Some(bytes) = disk_cache::read(&path) {
        if let Ok(mut baked) = serde_json::from_slice::<Baked>(&bytes) {
            baked.refinement.validate_topology()?;
            let count=baked.refinement.plan.stencils.len();
            ensure!(baked.geometry.vertices.len()==count && baked.refinement.uv.len()==count
                && baked.geometry.attributes.values().all(|rows|rows.len()==count)
                && baked.geometry.indices==baked.refinement.plan.indices,
                "cached subdivision output violates its topology/domain contract");
            baked.geometry.refinement = Some(Arc::new(baked.refinement));
            return Ok(baked.geometry);
        }
    }
    let (plan, uv_channels) = control_plan(buffers, source, &geometry, &indices)?;
    let positions: Vec<_> = geometry.vertices.iter().map(|v| v.POSITION).collect();
    let mut refinement = Refinement {
        plan,
        positions,
        input_indices: indices,
        input_faces: source.face_vertex_counts.clone(),
        input_vertex_ids: geometry.vertex_ids.clone(),
        uv: Vec::new(),
    };
    refinement.validate_topology()?;
    let mut uv_channels = uv_channels.into_iter();
    let [uv0, uv1] = [0, 1].map(|set| {
        let refined = if geometry.uv_sets & (1 << set) != 0 {
            uv_channels.next()
        } else {
            None
        };
        refined.unwrap_or_else(|| {
            let input: Vec<_> = geometry
                .vertices
                .iter()
                .map(|vertex| vertex.texcoord(set))
                .collect();
            refinement.vertex_attribute(&input)
        })
    });
    refinement.uv = uv0;
    let (positions, normals) = refinement.evaluate(&refinement.positions);
    ensure!(
        positions.iter().flatten().all(|v| v.is_finite()),
        "subdivision produced non-finite positions"
    );
    let colors = refinement.vertex_attribute(
        &geometry
            .vertices
            .iter()
            .map(|v| v.COLOR_0)
            .collect::<Vec<_>>(),
    );
    let uvs = refinement
        .uv
        .iter()
        .zip(uv1)
        .map(|(a, b)| [*a, b])
        .collect();
    let mut result = crate::geometry::Geometry::channels(
        positions,
        normals,
        uvs,
        refinement.plan.indices.clone(),
        geometry.uv_sets,
    );
    result.primitive_ids = if levels == 0 {
        geometry.primitive_ids.clone()
    } else {
        refinement.plan.primitive_ids.clone()
    };
    for (v, color) in result.vertices.iter_mut().zip(colors) {
        v.COLOR_0 = color;
    }
    for (name, values) in &geometry.attributes {
        result
            .attributes
            .insert(name.clone(), refinement.vertex_attribute(values));
    }
    // Reconstruct tangent space for the new topology and normals.
    tangents(&mut result);
    let baked = Baked {
        refinement: refinement.clone(),
        geometry: result,
    };
    if let Ok(bytes) = serde_json::to_vec(&baked) {
        let _ = disk_cache::write(&path, &bytes);
    }
    let mut result = baked.geometry;
    result.refinement = Some(Arc::new(refinement));
    Ok(result)
}
fn tangents(geometry: &mut crate::geometry::Geometry) {
    let mut t = vec![Vec3::ZERO; geometry.vertices.len()];
    let mut b = t.clone();
    for face in geometry.indices.chunks_exact(3) {
        let a = &geometry.vertices[face[0] as usize];
        let x = &geometry.vertices[face[1] as usize];
        let y = &geometry.vertices[face[2] as usize];
        let e1 = Vec3::from(x.POSITION) - Vec3::from(a.POSITION);
        let e2 = Vec3::from(y.POSITION) - Vec3::from(a.POSITION);
        let u1 = glam::Vec2::from(x.TEXCOORD_0) - glam::Vec2::from(a.TEXCOORD_0);
        let u2 = glam::Vec2::from(y.TEXCOORD_0) - glam::Vec2::from(a.TEXCOORD_0);
        let det = u1.perp_dot(u2);
        if det.abs() > f32::EPSILON {
            for &i in face {
                t[i as usize] += (e1 * u2.y - e2 * u1.y) / det;
                b[i as usize] += (e2 * u1.x - e1 * u2.x) / det;
            }
        }
    }
    for (i, v) in geometry.vertices.iter_mut().enumerate() {
        let n = Vec3::from(v.NORMAL);
        let tangent = (t[i] - n * n.dot(t[i])).normalize_or_zero();
        v.TANGENT = tangent
            .extend(if n.cross(tangent).dot(b[i]) < 0. {
                -1.
            } else {
                1.
            })
            .to_array();
    }
}

pub(crate) struct CpuDeform {
    pub(crate) base: Vec<Vertex>,
    refinement: Arc<Refinement>,
    influences: Vec<Influence>,
    morphs: Vec<[f32; 3]>,
}
impl CpuDeform {
    pub(crate) fn new(
        refinement: Arc<Refinement>,
        mut influences: Vec<Influence>,
        morphs: Vec<[f32; 3]>,
        joints: usize,
    ) -> Result<Self> {
        crate::deformation::normalize(&mut influences, refinement.positions.len(), 1, joints)
            .map_err(|_| anyhow::anyhow!("invalid subdivision skin weights"))?;
        Ok(Self {
            base: Vec::new(),
            refinement,
            influences,
            morphs,
        })
    }
    pub(crate) fn vertices(&self, matrices: &[Mat4], weights: &[f32]) -> Vec<Vertex> {
        let (positions, normals) = self.evaluate(matrices, weights);
        let mut geometry = crate::geometry::Geometry::new(self.base.clone(), self.refinement.plan.indices.clone(), 1);
        for ((v,p),n) in geometry.vertices.iter_mut().zip(positions).zip(normals) {v.POSITION=p;v.NORMAL=n;}
        tangents(&mut geometry);
        geometry.vertices
    }
    pub(crate) fn evaluate(
        &self,
        matrices: &[Mat4],
        weights: &[f32],
    ) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
        let cage = crate::deformation::positions(&self.refinement.positions,
            &self.influences, 1, &self.morphs, matrices, weights);
        self.refinement.evaluate(&cage)
    }
}

/// Each frame slot owns its two-pose CPU results. Alias draws share the leader.
pub(crate) fn frame_resources(
    s: &InstalledScene,
    r: &Renderer,
    frames: &mut [Option<FrameDeform>],
) -> Vec<Option<wgpu::Buffer>> {
    let mut buffers: Vec<Option<wgpu::Buffer>> = Vec::with_capacity(s.draws.len());
    for (i, draw) in s.draws.iter().enumerate() {
        let Some(deform) = draw.deform.as_ref().filter(|d| d.cpu.is_some()) else {
            buffers.push(None);
            continue;
        };
        if deform.leader < i {
            buffers.push(buffers[deform.leader].clone());
            continue;
        }
        let morphs = crate::gpu_memory::buffer(&r.device, &wgpu::BufferDescriptor {
            label: Some("frame subdivision poses"),
            size: deform.count as u64 * 3 * constants::MORPH_FLOATS as u64 * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let frame = frames[i].as_mut().unwrap();
        let pipeline = s.pipelines.deform_pipeline.get().unwrap();
        frame.bind = r.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("CPU subdivision through deformation"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                entry(0, deform.source.as_entire_binding()),
                entry(1, deform.influences.as_entire_binding()),
                entry(2, morphs.as_entire_binding()),
                entry(3, frame.params.as_entire_binding()),
                entry(4, frame.output.binding()),
                entry(5, frame.previous_params.as_entire_binding()),
                entry(6, frame.previous_output.binding()),
            ],
        });
        buffers.push(Some(morphs));
    }
    buffers
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires supported GPU and pinned Slang; set VORK_GPU_TESTS=1"]
    #[cfg(vork_private_tests)] // Uses private subdivision scenes.
    fn subdivision_fixture_frames_preserve_repeated_requests() -> Result<()> {
        let r = crate::test_renderer()?;
        for (name,source) in [
            ("skin",include_str!("../../../examples/subdivision-skin.json")), // export-example-private: cfg(vork_private_tests) fixture
            ("morph",include_str!("../../../examples/subdivision-deform.json")), // export-example-private: cfg(vork_private_tests) fixture
            ("hero",include_str!("../../../scenes/subdivision-hero.json")),
        ] {
            let mut scene:serde_json::Value=vork_scene::v2::from_test_str(source)?;
            let resolution=scene["render"]["resolution"].as_array().unwrap();
            let width=(resolution[0].as_u64().unwrap()/4).max(32) as u32;
            let height=(resolution[1].as_u64().unwrap()/4).max(32) as u32;
            scene["render"]["resolution"]=serde_json::json!([width,height]);
            v2::replace_integrator(&mut scene,serde_json::json!({"integrator":"raster","samples":4,"fast_gi":null,"reflections":"environment"}));
            let installed=r.install(v2::from_test_value(scene)?,std::path::Path::new("."))?;
            let mut slot=installed.create_frame_slot(&r,crate::ReadbackPrecision::Float)?;
            let mut images:std::collections::BTreeMap<u32,Vec<[f32;4]>>=std::collections::BTreeMap::new();
            for (index,time) in [0f32,0.25,0.,0.25].into_iter().enumerate() {
                slot.submit(&installed,&r,time)?;
                let output=slot.collect(&r)?;
                ensure!(output.rgba.chunks_exact(4).any(|pixel|pixel[..3].iter().any(|&value|value>100)),"{name}: fixture has no visible lit geometry");
                if let Some(expected)=images.get(&time.to_bits()) {
                    crate::test_linear::assert_linear_eq(output.linear_rgba.as_ref().unwrap(),expected);
                } else {images.insert(time.to_bits(),output.linear_rgba.clone().unwrap());}
                if let Some(directory)=std::env::var_os("GEOCHAIN_OUT") {
                    image::save_buffer(std::path::PathBuf::from(directory).join(format!("subdivision-{name}-{index}.png")),&output.rgba,width,height,image::ColorType::Rgba8)?;
                }
            }
        }
        Ok(())
    }

    #[test]
    fn crease_validation_uses_the_decoded_file_length() -> Result<()> {
        use serde_json::json;
        let dir = tempfile::tempdir()?;
        let points = [[0f32,0.,0.], [1.,0.,0.], [1.,1.,0.], [0.,1.,0.],
                      [1.,0.,0.], [2.,0.,1.], [2.,1.,1.], [1.,1.,0.]];
        std::fs::write(dir.path().join("positions.bin"), points.iter().flatten()
            .flat_map(|p| p.to_le_bytes()).collect::<Vec<_>>())?;
        let document = json!({"version":2,"nodes":[],"geometry":{"cage":{
            "attributes":{"POSITION":{"type":"vec3","file":"positions.bin"},
                "TEXCOORD_0":{"type":"vec2","data":[[0,0],[1,0],[1,1],[0,1],[0,0],[1,0],[1,1],[0,1]]}},
            "face_vertex_counts":[4,4],"subdivision":{"render_levels":1}
        }}});
        let scene = crate::decode_scene_document(&serde_json::to_vec(&document)?, &dir.path().join("scene.json"))?;
        let buffers = buffers::SceneBuffers::decode(&scene, dir.path())?;
        let mut cage = buffers::geometry_v2(&scene, "cage", &buffers, &[], 0, None)?;
        cage.vertex_ids = vec![0, 1, 2, 3, 1, 4, 5, 2];
        let mut source = scene.geometry["cage"].clone();
        source.crease_edge.push(v2::EdgeCrease { vertices: [0, points.len() as u32], crease: 1. });
        let error = control_plan(&buffers, &source, &cage, &(0..8).collect::<Vec<_>>())
            .err().expect("out-of-range crease");
        assert!(error.to_string().contains("invalid crease edge"), "{error:#}");
        Ok(())
    }

    #[test]
    fn query_bounds_match_the_render_cage_on_touching_patches() -> Result<()> {
        use serde_json::json;
        let document = json!({"version":2, "nodes":[
            {"type":"mesh","name":"patches","geometry":"cage"},
            {"type":"camera","name":"view"}
        ],"geometry":{"cage":{"attributes":{
            "POSITION":{"type":"vec3","data":[[-2,0,0],[0,0,2],[0,1,2],[-2,1,0],
                                              [0,0,2],[3,0,-1],[3,1,-1],[0,1,2]]},
            "TEXCOORD_0":{"type":"vec2","data":[[0,0],[1,0],[1,1],[0,1],
                                                 [1,0],[2,0],[2,1],[1,1]]}},
            "face_vertex_counts":[4,4],"subdivision":{"render_levels":2}
        }}});
        let dir = tempfile::tempdir()?;
        let scene = crate::decode_scene_document(&serde_json::to_vec(&document)?, &dir.path().join("scene.json"))?;
        let buffers = buffers::SceneBuffers::decode(&scene, dir.path())?;
        let cage = buffers::geometry_v2(&scene, "cage", &buffers, &[], 0, None)?;
        let (plan, _) = control_plan(&buffers, &scene.geometry["cage"], &cage, &(0..8).collect::<Vec<_>>())?;
        let points = plan.evaluate(&cage.vertices.iter().map(|v| v.POSITION).collect::<Vec<_>>());
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for &index in &plan.indices {
            let point = Vec3::from(points[index as usize]);
            lo = lo.min(point);
            hi = hi.max(point);
        }
        let answer = crate::ask::scene(scene, dir.path(), &json!([{"node":"patches","read":"bounds","at":0}]))?;
        assert_eq!(answer[0], json!([lo.to_array(), hi.to_array()]));
        Ok(())
    }

    #[test]
    fn authored_uv_seam_stays_joined() -> Result<()> {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/audit110-seam.json");
        let scene = crate::load_scene_document(&file)?;
        let buffers = buffers::SceneBuffers::decode(&scene, file.parent().unwrap())?;
        let cage = buffers::geometry_v2(&scene, "strip", &buffers, &[], 0, None)?;
        assert!(cage.vertex_ids.is_empty());
        let (plan, uv) = control_plan(&buffers, &scene.geometry["strip"], &cage, &(0..8).collect::<Vec<_>>())?;
        let positions: Vec<_> = cage.vertices.iter().map(|v| v.POSITION).collect();
        let points = plan.evaluate(&positions);
        let normals = plan.normals(&points);

        // The same folded strip authored with six points, shared indices and no UV channel.
        let shared = Plan::new(6, &[0, 1, 2, 3, 1, 4, 5, 2], Some(&[4, 4]), &[], 2, false, true)?;
        let expected = shared.evaluate(&[0, 1, 2, 3, 5, 6].map(|row| positions[row]));
        let expected_normals = shared.normals(&expected);
        let mut seam_points = 0;
        for (point, normal) in expected.iter().zip(expected_normals) {
            let rows: Vec<_> = points.iter().enumerate()
                .filter_map(|(row, p)| (p == point).then_some(row)).collect();
            assert!(!rows.is_empty(), "missing shared-strip point {point:?}");
            for &row in &rows {
                assert!((Vec3::from(normals[row]) - Vec3::from(normal)).length() < 1e-5);
            }
            if let [a, b] = rows[..] {
                let [u, v] = uv[0][a];
                let [other_u, other_v] = uv[0][b];
                assert!((u - other_u).abs() > 0.5 && (v - other_v).abs() < 1e-5);
                seam_points += 1;
            } else {
                assert_eq!(rows.len(), 1);
            }
        }
        assert_eq!(seam_points, 5);
        assert_eq!(points.len(), expected.len() + seam_points);
        Ok(())
    }

    #[test]
    fn uv_seams_share_refined_positions_and_normals() -> Result<()> {
        let positions = vec![
            [0., 0., 0.],
            [1., 0., 0.],
            [1., 1., 0.],
            [0., 1., 0.],
            [1., 0., 0.],
            [2., 0., 1.],
            [2., 1., 1.],
            [1., 1., 0.],
        ];
        let indices: Vec<_> = (0..8).collect();
        let uv = positions
            .iter()
            .enumerate()
            .map(|(i, p)| [[p[0] + if i < 4 { 0. } else { 10. }, p[1]], [p[0], p[1]]])
            .collect();
        let mut geometry =
            crate::geometry::Geometry::channels(positions.clone(), vec![[0.; 3]; 8], uv, vec![], 3);
        // Explicitly distinct control points retain their boundary even with matching streams.
        geometry.vertex_ids = (0..8).collect();
        let (disconnected, _) = plan_cage(&geometry, &indices, Some(&[4, 4]), &[],
            2, false, true, |_, _| true)?;
        let reference = Plan::new(8, &indices, Some(&[4, 4]), &[], 2, false, true)?;
        assert_eq!(disconnected.evaluate(&positions), reference.evaluate(&positions));
        // A split operation can identify the two rows derived from each original endpoint.
        geometry.vertex_ids = vec![0, 1, 2, 3, 1, 4, 5, 2];
        for (levels, simple, limit) in [(1, true, false), (2, false, false), (2, false, true)] {
            let (plan, uv) = plan_cage(
                &geometry,
                &indices,
                Some(&[4, 4]),
                &[],
                levels,
                simple,
                limit,
                |_, _| true,
            )?;
            let welded = Plan::new(
                6,
                &[0, 1, 2, 3, 1, 4, 5, 2],
                Some(&[4, 4]),
                &[],
                levels,
                simple,
                limit,
            )?;
            let expected = welded.evaluate(
                &positions
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &p)| (i != 4 && i != 7).then_some(p))
                    .collect::<Vec<_>>(),
            );
            let positions = plan.evaluate(&positions);
            let normals = plan.normals(&positions);
            let mut seam_pairs = 0;
            for (i, p) in positions.iter().enumerate() {
                assert!(expected.contains(p));
                for (j, _) in positions[..i].iter().enumerate().filter(|(_, q)| *q == p) {
                    assert_eq!(normals[i], normals[j]);
                    assert_eq!(uv[1][i], uv[1][j]);
                    assert!((uv[0][i][0] - uv[0][j][0]).abs() > 9.);
                    seam_pairs += 1;
                }
            }
            assert_eq!(seam_pairs, (1 << levels) + 1);
            assert_eq!(plan.primitive_ids, welded.primitive_ids);
        }
        let (unjoined, uv) = plan_cage(
            &geometry,
            &indices,
            Some(&[4, 4]),
            &[],
            1,
            true,
            false,
            |a, b| a == b,
        )?;
        assert_eq!(unjoined.stencils.len(), 18);
        assert!(uv.is_empty());
        Ok(())
    }

    #[test]
    fn subdivision_follows_skinning_and_morphs() -> Result<()> {
        let p = vec![[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]];
        let refinement = Arc::new(Refinement {
            plan: Plan::new(4, &[0, 1, 2, 3], Some(&[4]), &[], 1, true, false)?,
            positions: p,
            input_indices: vec![0,1,2,3],
            input_faces: Some(vec![4]),
            input_vertex_ids: Vec::new(),
            uv: vec![[0.; 2]; 9],
        });
        let influences = (0..4)
            .map(|i| Influence {
                JOINTS_0: [if i == 1 || i == 2 { 1 } else { 0 }; 4],
                WEIGHTS_0: [1., 0., 0., 0.],
            })
            .collect();
        let cpu = CpuDeform::new(
            refinement,
            influences,
            vec![[0., 0., 0.], [0., 0., 0.], [0., 0.4, 0.], [0., 0., 0.]],
            2,
        )?;
        let (positions, _) = cpu.evaluate(
            &[
                Mat4::IDENTITY,
                Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2),
            ],
            &[1.],
        );
        assert!(
            positions
                .iter()
                .any(|p| Vec3::from(*p).abs_diff_eq(Vec3::new(0., 0.6, -0.5), 1e-6)),
            "subdivide the deformed cage, rather than skinning interpolated bind vertices"
        );
        Ok(())
    }
}

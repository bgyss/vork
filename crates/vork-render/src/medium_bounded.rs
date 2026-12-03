//! Mesh-bounded media use the same compiled point evaluator and transport.
use super::*;

use std::collections::{BTreeMap, BTreeSet};
use vork_slang::registry::{
    MEDIUM_CEILING_BINDING_BACK, MEDIUM_CEILING_FLAG, MEDIUM_CEILING_VALUE_BACK,
    MEDIUM_TRACKING_BOUND_BACK,
};

fn append_input_record(
    words: &mut Vec<u32>, inputs: &[u32], tracking: bool, ceiling: Option<(u32, u32)>,
) -> u32 {
    let prefix = if ceiling.is_some() { MEDIUM_CEILING_BINDING_BACK }
        else if tracking { MEDIUM_TRACKING_BOUND_BACK }
        else { 0 };
    let base = words.len() + prefix;
    words.resize(base, 0);
    if let Some((binding, value)) = ceiling {
        words[base - MEDIUM_CEILING_BINDING_BACK] = binding;
        words[base - MEDIUM_CEILING_VALUE_BACK] = value;
    }
    words.extend_from_slice(inputs);
    // Input bases also identify instances in emitting dispatch.
    if inputs.is_empty() { words.push(0); }
    base as u32
}

#[test]
fn medium_input_encoder_preserves_the_packed_record() {
    let mut words = vec![99];
    let value = 0.75f32.to_bits();
    assert_eq!(append_input_record(&mut words, &[23, 42], false, Some((7, value))), 4);
    assert_eq!(words, [99, 7, value, 0, 23, 42]);
    assert_eq!(append_input_record(&mut words, &[], true, None), 7);
    assert_eq!(append_input_record(&mut words, &[13], false, None), 8);
    assert_eq!(words, [99, 7, value, 0, 23, 42, 0, 0, 13]);
}

#[test]
fn staged_medium_reads_the_shared_record_offsets() {
    let shader = include_str!("../shaders/staged_medium.slang").split_whitespace().collect::<String>();
    for (access, count) in [
        ("material_words[frame.medium.x+REG_MEDIUM_CEILING_FLAG]", 1),
        ("material_words[input_base-REG_MEDIUM_CEILING_VALUE_BACK]", 1),
        ("material_words[input_base-REG_MEDIUM_CEILING_BINDING_BACK]", 1),
        ("material_words[context.input_base-REG_MEDIUM_TRACKING_BOUND_BACK]", 1),
        ("material_words[instance.context.input_base-REG_MEDIUM_TRACKING_BOUND_BACK]", 1),
    ] {
        assert_eq!(shader.matches(access).count(), count, "shader read drifted from {access}");
    }
}

// Small convex carriers retain their plane fast path; all others use the BVH.
#[path = "medium_convex.rs"]
mod convex_spike;

pub(crate) struct Installed {
    domains: BTreeMap<String, ((Vec3, Vec3), Option<(Vec3, Vec3)>)>,
    names: BTreeMap<String, (u32, u32)>,
    programs: BTreeMap<String, (vork_slang::MediumProgram, Vec<u32>)>,
}
/// The proofs needed to replace a finite medium without revisiting its carrier mesh.
pub(crate) struct EditLayout {
    names: BTreeMap<String, (u32, u32)>,
    domains: BTreeMap<String, ((Vec3, Vec3), Option<(Vec3, Vec3)>)>,
    layouts: BTreeMap<String, (serde_json::Value, bool)>,
    prefix: Vec<u32>,
}

impl super::Installed {
    pub(crate) fn edit_layout(&self) -> Result<Option<EditLayout>> {
        if self.words[2] != u32::MAX || !self.inputs.is_empty()
            || self.instances.programs.values().any(|(program, _)| program.inputs.fields.iter()
                .any(|field| !matches!(field.ty, vork_slang::Type::Float | vork_slang::Type::Int |
                    vork_slang::Type::Uint | vork_slang::Type::Bool | vork_slang::Type::Vector(_)))) {
            return Ok(None);
        }
        let mut prefix = self.words[..self.words[16] as usize + self.native.point_entries.len()].to_vec();
        // The immutable carrier descriptor and callable offsets are assigned after packing.
        for i in [0, 1, 14, 15, 17] { prefix[i] = 0; }
        let layouts = self.instances.programs.iter().map(|(name, (p, words))| {
            let inputs = p.inputs.varying_words(words, &Default::default());
            let spectral = p.needs_spectral(&programs::abi(), &inputs)?;
            Ok((name.clone(), (serde_json::to_value(&p.inputs)?, spectral)))
        }).collect::<Result<_>>()?;
        Ok(Some(EditLayout { names: self.instances.names.clone(), domains: self.instances.domains.clone(), layouts, prefix }))
    }
}

impl EditLayout {
    pub(crate) fn contains(&self, name: &str) -> bool { self.names.contains_key(name) }

    pub(crate) fn replacement(&self, r: &Renderer, scene: &v2::Scene, base: &Path,
        animation: &animation::Plan, offset: u32) -> Result<Option<(Native, Vec<(usize, u32)>)>> {
        let mut next = install(r, scene, None, base, &self.names.keys().cloned().collect())?;
        next.prepare_point_work(scene)?;
        let Some(layout) = next.edit_layout()? else { return Ok(None) };
        if layout.names != self.names || layout.layouts != self.layouts || layout.prefix != self.prefix {
            return Ok(None);
        }
        next.instances.domains.clone_from(&self.domains);
        let mut words = std::mem::take(&mut next.words);
        next.certify_inputs(scene, animation, offset, &mut words)?;
        let writes = self.domains.keys().map(|name| {
            let slot = self.names[name].1 as usize - MEDIUM_TRACKING_BOUND_BACK;
            (offset as usize + slot, words[slot])
        }).collect();
        Ok(Some((next.native, writes)))
    }
}

impl Installed {
    /// A spatially and temporally constant, resource-free world program whose
    /// complete coefficient expressions prove vacuum needs no transport pass.
    pub(super) fn world_is_vacuum(&self, scene: &v2::Scene, name: &str) -> Result<bool> {
        if crate::proofs::Group::Fog.disabled() { return Ok(false); }
        let (program, words) = &self.programs[name];
        if !program.homogeneous || program.time_dependent || program.inputs.fields.iter().any(|f|
            !matches!(f.ty, vork_slang::Type::Float | vork_slang::Type::Int | vork_slang::Type::Uint | vork_slang::Type::Bool | vork_slang::Type::Vector(_))) {
            return Ok(false);
        }
        let dynamic = crate::materials::animated_inputs(scene)?.remove(name).unwrap_or_default();
        let proof = program.inputs.varying_words(words, &dynamic);
        let abi = programs::abi();
        // This is an optional identity proof; unsupported interval operations
        // retain the existing transport rather than rejecting a valid medium.
        Ok(program.emission_free_for_inputs(&abi, &proof).unwrap_or(false)
            && program.extinction_majorant(&abi, &proof, [[0.,0.];3], [0.,0.]).is_ok_and(|bound| bound == 0.))
    }
}
pub(super) fn install(
    r: &Renderer,
    scene: &v2::Scene,
    world: Option<&str>,
    base: &Path,
    finite: &BTreeSet<String>,
) -> Result<super::Installed> {
    let mut names = BTreeMap::new();
    for name in finite.iter().map(String::as_str).chain(world) {
        names.insert(name.to_owned(), (0, 0));
    }
    // Header: descriptor offset/count, world program/base. All offsets are relative
    // to frame.medium.x so material records and program words stay in one table.
    let mut words = vec![0, 0, u32::MAX, 0];
    let mut input_bindings = Vec::new();
    let animated = crate::materials::animated_inputs(scene)?;
    let mut native = Native {
        opaque_views: !scene.render.background.transparent()
            && scene.images.values().all(|image| image.render.as_ref().is_none_or(|render| !render.background.transparent())),
        ..Native::default()
    };
    let mut native_dispatch = String::from(
        "export MediumSample volume_coefficients(uint id,float3 p,MediumTransportContext context) {switch(id) {\n",
    );
    let mut programs = BTreeMap::new();
    // A majorant is stored beside its existing input words only when a sampled
    // consumer needs heterogeneous tracking. Homogeneous/raster installs retain
    // their original layout and allocate no tracking metadata.
    let mut compiled=names.keys().map(|name|Ok((name.clone(),compile(r,scene,name,base,Some(name.as_str()) == world)?))).collect::<Result<BTreeMap<_,_>>>()?;
    // A material can bind the infinite world and a closed carrier. The audit
    // gives the carrier a tracking entry while retaining world admission and
    // sharing the same input base, including its animated bindings.
    let world_variant = if crate::proofs::Group::Fog.disabled() {
        world.filter(|name| finite.contains(*name)).and_then(|name| {
            let (program, _) = compiled.get_mut(name).unwrap();
            if !program.homogeneous { return None; }
            let world_program = program.clone();
            force_tracking(program);
            Some(world_program)
        })
    } else {
        None
    };
    native.world_only=finite.is_empty();
    native.homogeneous=compiled.values().all(|(p,_)|p.homogeneous);
    native.finite_analytic=finite.iter().all(|name| compiled[name].0.homogeneous || scene.materials[name].program == "std/height_fog");
    native.dense_grids_only=scene.buffers.values().any(|b|b.dims.is_some()) && scene.buffers.values().all(|b|b.grid.is_none());
    native.scattering_free=compiled.values().all(|(p,_)|p.scattering_free);
    native.emission_free=compiled.values().all(|(p,_)|p.emission_free);
    native.time_dependent=compiled.values().any(|(p,_)|p.time_dependent);
    let tracking=!native.homogeneous && scene.render.settings.integrator.is_path();
    native.tracking=tracking;
    native.point.push_str("import vork_medium_point;\n");
    let height_fog = names.keys().find(|name| scene.materials[*name].program == "std/height_fog");
    let analytic_absorption = height_fog.is_some() && native.finite_analytic
        && native.scattering_free && native.emission_free;
    words.push(u32::from(height_fog.is_some()) | (u32::from(analytic_absorption) << 1));
    // Store reflected locations so animated inputs and stills use the same table.
    let declared = names.keys().any(|name| scene.materials[name].extinction_majorant.is_some());
    words.resize(MEDIUM_CEILING_FLAG + 1, 0); // Callable bases, boundary encoding and program table.
    words[MEDIUM_CEILING_FLAG] = u32::from(declared);
    words[5] = words.len() as u32;
    for field in ["density", "falloff", "base_height", "density2", "falloff2", "base_height2", "color", "absorption_color", "color2", "absorption_color2"] {
        let location = if let Some(name) = height_fog {
            let (index, input) = compiled[name].0.inputs.fields.iter().enumerate()
                .find(|(_, input)| input.name == field).context("missing std/height_fog input")?;
            (index as u32) << 16 | input.offset as u32
        } else { 0 };
        words.push(location);
    }
    let mut point_homogeneous=Vec::new();
    let mut path_homogeneous=String::from("public bool path_medium_homogeneous(uint id) {switch(id) {\n");
    if let Some(name) = world {
        let program = world_variant.as_ref().unwrap_or(&compiled[name].0);
        if !program.homogeneous && scene.materials[name].program != "std/height_fog" {
            native.sampled_error=Some(format!("sampled heterogeneous world medium {name} needs a finite domain; use std/height_fog with the same height-fog parameters or bind the authored program to a closed mesh (vork help fog)"));
        }
    }
    let mut register = |program: &vork_slang::MediumProgram, height_program| {
        let key = (program.native_point.clone(), height_program);
        if let Some(&id) = programs.get(&key) {
            return id;
        }
        let id = programs.len() as u32;
        point_homogeneous.push(u32::from(program.homogeneous) | (u32::from(height_program) << 1));
        programs.insert(key, id);
        let point = native_coefficients(program, id, true, &mut native);
        native.point.push_str(&point);
        path_homogeneous.push_str(&format!("case {id}u: return {};\n", program.homogeneous));
        native_dispatch.push_str(&format!("case {id}u: return volume_{id}_medium_point(p,context);\n"));
        id
    };
    for (name, offsets) in &mut names {
        let (program,inputs)=&compiled[name];
        let ceiling = if declared {
            let ceiling = scene.materials[name].extinction_majorant;
            ensure!(ceiling.is_none_or(|v| v.is_finite() && v >= 0.), "medium {name:?}: extinction_majorant must be finite and nonnegative");
            let binding = scene.materials.keys().position(|key| key == name).context("missing medium material")?;
            Some((binding as u32 + 1, ceiling.unwrap_or(-1.).to_bits()))
        } else { None };
        let base = append_input_record(&mut words, inputs, tracking, ceiling);
        if animated.contains_key(name) {
            input_bindings.push((name.clone(), base as usize, program.inputs.clone(), 0.));
        }
        *offsets = (register(program, scene.materials[name].program == "std/height_fog"), base);
    }
    if let Some(world) = world {
        let (id, base) = names[world];
        words[2] = world_variant.as_ref().map_or(id, |program| register(program, false));
        words[3] = base;
    }
    path_homogeneous.push_str("default: return true;}}\n");native.point.push_str(&path_homogeneous);
    words[16]=words.len() as u32;
    words.extend(point_homogeneous);
    native_dispatch.push_str("default: return MediumSample();}}\n");
    native.point.push_str(&native_dispatch.replace("export MediumSample volume_coefficients","public MediumSample path_medium_coefficients"));
    Ok(super::Installed {
        native,
        words,
        instances: Installed { names, programs: compiled, domains: BTreeMap::new() },
        inputs: input_bindings,
    })
}

impl super::Installed {
    pub(crate) fn mesh_words<'a>(
        &mut self,
        static_models: &[Option<Mat4>],
        scene: &v2::Scene,
        draws: &[install::Draw],
        roots: &[install::MeshRoot],
        materials: &BTreeMap<String, usize>,
        buffers: &crate::buffers::SceneBuffers,
        source: impl Fn(u32) -> Option<&'a v2::Geometry>,
        stages: &BTreeMap<String, programs::Stages>,
        allow_convex: bool,
    ) -> Result<()> {
        let bounded=&mut self.instances;
        let bindings: BTreeMap<_, _> = materials
            .iter()
            .filter_map(|(name, index)| {
                bounded.names.get(name).map(|binding| (*index, (name.as_str(), *binding)))
            })
            .collect();
        let animated = crate::materials::animated_inputs(scene)?;
        if self.native.tracking {
            for name in bounded.names.keys() {
                let (program, _)=&bounded.programs[name];
                if program.homogeneous || scene.materials[name].program == "std/height_fog" {continue;}
                let mut bounds=(Vec3::splat(f32::INFINITY),Vec3::splat(f32::NEG_INFINITY));
                let mut world = Some(bounds);
                for draw in draws.iter().filter(|d|materials.get(name)==Some(&d.material)) {
                    for id in draw.instances.clone() {
                        world = world.zip(static_models[id as usize]).and_then(|((lo,hi),model)| {
                            let (a,b) = crate::shadow_envelope::transformed(model,draw.bounds);
                            (a.is_finite() && b.is_finite()).then(|| (lo.min(a),hi.max(b)))
                        });
                    }
                    bounds.0=bounds.0.min(draw.bounds.0);bounds.1=bounds.1.max(draw.bounds.1);
                }
                if bounds.0.is_finite() {
                    bounded.domains.insert(name.clone(), (bounds, world));
                }
            }
        }
        let mut descriptors = Vec::new();
        let mut phased = BTreeMap::new();
        self.native.convex = allow_convex;
        for draw in draws {
            let Some(&(material_name, (program, inputs))) = bindings.get(&draw.material) else {
                continue;
            };
            let interior = stages[material_name].surface;
            if interior {
                ensure!(!stages[material_name].displacement && !draw.evaluated()
                    && draw.instances.clone().all(|i| static_models[i as usize].is_some()),
                    "material {material_name}: moving or deformed interior media need moving-surface carrier support; bake a static closed mesh");
            }
            ensure!(
                !draw.evaluated(),
                "stage 1 fog does not support deformed carrier boundaries; bake a closed triangle mesh first"
            );
            let sphere = draw.procedural_points.as_ref().is_some_and(|p| p.sphere);
            let mesh_triangles = if sphere {
                None
            } else {
                let geometry = draw
                    .exit_geometry
                    .as_ref()
                    .context("unsupported stage 1 fog carrier geometry; use a closed triangle mesh, or render the volume externally")?;
                ensure!(
                    draw.primitive_start == 0 && draw.count as usize == geometry.indices.len(),
                    "stage 1 fog needs one closed material group per carrier; split carriers into separate meshes"
                );
                Some(boundary_triangles(geometry)?)
            };
            let root = self.words.len() as u32;
            // A zero end offset tags a plane record. BVH records always have
            // a nonzero exclusive end.
            let end = if interior {
                // The optical stack determines membership. Only the broad-phase
                // segment test reads this root, so no second mesh BVH is needed.
                self.words.extend(draw.bounds.0.to_array().map(|x| x.next_down().to_bits()));
                self.words.push(0);
                self.words.extend(draw.bounds.1.to_array().map(|x| x.next_up().to_bits()));
                self.words.push(0);
                0
            } else if sphere {
                let geometry = source(draw.object).context("missing point carrier source")?;
                let centers = &buffers.data[&geometry.attributes["POSITION"]];
                let widths = &buffers.data[geometry.widths.as_ref().context("missing point widths")?];
                let mut spheres = (draw.primitive_start as usize..draw.primitive_start as usize + draw.vertex_count as usize)
                    .map(|row| {
                        let center = Vec3::from_array(std::array::from_fn(|axis| f32::from_bits(centers.words[row*3+axis])));
                        (center, f32::from_bits(widths.words[row]) * 0.5)
                    }).collect::<Vec<_>>();
                boundary_bvh(&mut self.words, &mut spheres);
                self.native.convex = false;
                vork_slang::registry::MEDIUM_SPHERE_CARRIER
            } else {
                let mut triangles = mesh_triangles.expect("mesh carrier boundaries validated above");
                // Bound certification cost while allowing larger carriers through the BVH.
                let convex = if allow_convex && triangles.len() <= convex_spike::MAX_FACES {
                    let faces: Vec<_> = triangles.iter().map(|t| t.map(|p| p.to_array())).collect();
                    convex_spike::Convex::certify(&faces).ok()
                } else {
                    None
                };
                // A zero end offset tags a plane record. BVH records always have
                // a nonzero exclusive end.
                if let Some(carrier) = convex {
                    self.words.extend(draw.bounds.0.to_array().map(|x| x.next_down().to_bits()));
                    self.words.push(0);
                    self.words.extend(draw.bounds.1.to_array().map(|x| x.next_up().to_bits()));
                    self.words.push(0);
                    self.words[root as usize + 7] = carrier.planes.len() as u32;
                    for (normal, anchor) in carrier.planes {
                        let magnitude = normal.iter().map(|v|v*v).sum::<f64>().sqrt();
                        self.words.extend(normal.map(|v| (v / magnitude) as f32).map(f32::to_bits));
                        self.words.extend(anchor.map(|v|v as f32).map(f32::to_bits));
                    }
                    0
                } else {
                    self.native.convex = false;
                    boundary_bvh(&mut self.words, &mut triangles);
                    self.words.len() as u32
                }
            };
            for object in draw.instances.clone() {
                let time_offset=roots[object as usize].time_offset;
                let input=if time_offset == 0. || !animated.contains_key(material_name) {inputs} else if let Some(&base)=phased.get(&(program,inputs,time_offset.to_bits())) {base} else {
                    let (name,_,layout,_)=self.inputs.iter().find(|(name,base,_,offset)|name == material_name && *base==inputs as usize && *offset==0.).context("medium input binding")?;
                    {
                        let (name,layout)=(name.clone(),layout.clone());
                        let compiled=&bounded.programs[&name];
                        let input_base = inputs as usize;
                        let ceiling = (self.words[MEDIUM_CEILING_FLAG] != 0).then(|| (
                            self.words[input_base - MEDIUM_CEILING_BINDING_BACK],
                            self.words[input_base - MEDIUM_CEILING_VALUE_BACK],
                        ));
                        let base = append_input_record(
                            &mut self.words, &compiled.1, self.native.tracking && !compiled.0.homogeneous, ceiling,
                        );
                        self.inputs.push((name,base as usize,layout,time_offset));
                        phased.insert((program,inputs,time_offset.to_bits()),base);
                        base
                    }
                };
                descriptors.extend([
                    object,
                    root,
                    end,
                    program | (u32::from(interior) << 31),
                    input,
                    u32::MAX, // Dense solid ID assigned after draw regrouping.
                ]);
            }
        }
        self.words[15]=u32::from(self.native.convex);
        self.words[0] = self.words.len() as u32;
        self.words[1] = (descriptors.len() / constants::MEDIUM_BOUND_WORDS) as u32;
        self.words.extend(descriptors);
        Ok(())
    }
}

trait BoundaryPrimitive {
    fn center(&self) -> Vec3;
    fn bounds(&self) -> (Vec3, Vec3);
    fn write(&self, words: &mut Vec<u32>);
}

impl BoundaryPrimitive for [Vec3; 3] {
    fn center(&self) -> Vec3 { (self[0] + self[1] + self[2]) / 3. }
    fn bounds(&self) -> (Vec3, Vec3) {
        (self[0].min(self[1]).min(self[2]), self[0].max(self[1]).max(self[2]))
    }
    fn write(&self, words: &mut Vec<u32>) {
        for p in self { words.extend(p.to_array().map(f32::to_bits)); }
    }
}

impl BoundaryPrimitive for (Vec3, f32) {
    fn center(&self) -> Vec3 { self.0 }
    fn bounds(&self) -> (Vec3, Vec3) {
        let extent = Vec3::splat(self.1.max(0.));
        (self.0 - extent, self.0 + extent)
    }
    fn write(&self, words: &mut Vec<u32>) {
        words.extend(self.0.to_array().map(f32::to_bits));
        words.push(self.1.to_bits());
    }
}

// Preorder, threaded BVH. Both leaf formats use the same node header and escape offsets.
fn boundary_bvh<T: BoundaryPrimitive>(words: &mut Vec<u32>, primitives: &mut [T]) {
    let at = words.len();
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    let mut centers_lo = lo;
    let mut centers_hi = hi;
    for primitive in primitives.iter() {
        let center = primitive.center();
        centers_lo = centers_lo.min(center);
        centers_hi = centers_hi.max(center);
        let (min, max) = primitive.bounds();
        lo = lo.min(min);
        hi = hi.max(max);
    }
    words.extend(lo.to_array().map(|v| v.next_down().to_bits()));
    words.push(0);
    words.extend(hi.to_array().map(|v| v.next_up().to_bits()));
    words.push(0);
    if primitives.len() <= constants::MEDIUM_BVH_LEAF_TRIANGLES {
        words[at + 7] = primitives.len() as u32;
        for primitive in primitives { primitive.write(words); }
    } else {
        let extent = centers_hi - centers_lo;
        let axis = if extent.x >= extent.y && extent.x >= extent.z {0} else if extent.y >= extent.z {1} else {2};
        let mid = primitives.len() / 2;
        primitives.select_nth_unstable_by(mid, |a, b| a.center()[axis].total_cmp(&b.center()[axis]));
        let (left, right) = primitives.split_at_mut(mid);
        boundary_bvh(words, left);
        boundary_bvh(words, right);
    }
    words[at + 3] = words.len() as u32;
}

/// Zero-area faces enclose no volume. Check the closed, oriented surface that
/// will actually be used for boundary crossings, welding only exact positions.
fn boundary_triangles(geometry: &geometry::Geometry) -> Result<Vec<[Vec3; 3]>> {
    let position = |index: u32| geometry.vertices[index as usize].POSITION;
    let describe_edge = |a, b| format!("{a} {:?} -> {b} {:?}", position(a), position(b));
    let faces = geometry.indices.chunks_exact(3).filter_map(|face| {
        let indices = [face[0], face[1], face[2]];
        let points = indices.map(|i| Vec3::from_array(position(i)));
        // Use f64 so the area test has no scene-scale tolerance and avoids
        // overflow or underflow for small and large f32 meshes.
        let [a, b, c] = points.map(|p| p.as_dvec3());
        ((b - a).cross(c - a) != glam::DVec3::ZERO).then_some((indices, points))
    });
    let mut triangles = Vec::with_capacity(geometry.indices.len() / 3);
    triangles.extend(faces.clone().map(|(_, points)| points));
    if triangles.is_empty() {
        let edge = geometry.indices.first_chunk::<2>()
            .map(|&[a, b]| format!(" (first removed triangle edge {})", describe_edge(a, b)))
            .unwrap_or_default();
        bail!("volume boundary has no nonzero-area triangles{edge}; use a closed triangle mesh with nonzero-area faces");
    }
    let keys = |face: [Vec3; 3]| face.map(|p| geometry::weld_key(p.to_array()));
    let (edges, _) = geometry::triangle_edge_uses(triangles.iter().copied().map(keys));
    if edges.values().any(|&uses| uses != (2, 0)) {
        // Check in source order so the first diagnostic is repeatable.
        for (indices, points) in faces {
            let corners = keys(points);
            for i in 0..3 {
                let next = (i + 1) % 3;
                let mut edge = [corners[i], corners[next]];
                edge.sort_unstable();
                let (count, winding) = edges[&edge];
                if (count, winding) != (2, 0) {
                    let problem = match count {
                        1 => "has only one incident face; weld the seam so its positions match exactly, or close the hole".to_owned(),
                        2 => "has two incident faces with the same winding; reverse one face so they traverse the edge in opposite directions".to_owned(),
                        _ => format!("has {count} incident faces; remove extra faces so exactly two meet at the edge"),
                    };
                    bail!(
                        "volume boundary must be a closed, consistently oriented manifold mesh; edge {} {problem}",
                        describe_edge(indices[i], indices[next])
                    );
                }
            }
        }
    }
    Ok(triangles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires GPU and pinned Slang"]
    fn fog_audit_tracks_a_shared_material_only_on_the_finite_binding() -> Result<()> {
        if std::env::var("VORK_NO_PROOFS").as_deref() != Ok("fog") {
            let status = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", std::thread::current().name().unwrap(), "--ignored", "--nocapture"])
                .env("VORK_NO_PROOFS", "fog").status()?;
            ensure!(status.success(), "fog audit installation failed");
            return Ok(());
        }
        let mut value = serde_json::json!({
            "version": 2, "programs":{"fog":{"source":"import vork; struct Inputs { float density = 0.25; }; MediumCoefficients medium(MediumContext context, Inputs i) { MediumCoefficients m = {}; m.absorption = float3(i.density); return m; }"}},
            "materials":{"mist":{"program":"fog","inputs":{"density":0.5}}}, "nodes":[]
        });
        v2::replace_integrator(&mut value, serde_json::json!({"integrator":"path","denoiser":null}));
        let scene = v2::from_test_value(value)?;
        let r = Renderer::new()?;
        let installed = install(&r, &scene, Some("mist"), Path::new("."), &BTreeSet::from(["mist".into()]))?;
        let world = installed.words[2] as usize;
        let (finite, finite_base) = installed.instances.names["mist"];
        let flags = &installed.words[installed.words[16] as usize..];
        eprintln!("fog-off world/finite homogeneous flags: [{}, {}]; reference: [1, 0]",
            flags[world] & 1, flags[finite as usize] & 1);
        assert_eq!([flags[world] & 1, flags[finite as usize] & 1], [1, 0]);
        assert!(installed.native.tracking);
        assert_eq!(installed.words[3], finite_base, "both roles share the reflected input words");
        Ok(())
    }

    fn cube() -> geometry::Geometry {
        let vertices = [
            [-0.5, -0.5, -0.5],
            [0.5, -0.5, -0.5],
            [0.5, 0.5, -0.5],
            [-0.5, 0.5, -0.5],
            [-0.5, -0.5, 0.5],
            [0.5, -0.5, 0.5],
            [0.5, 0.5, 0.5],
            [-0.5, 0.5, 0.5],
        ]
        .into_iter()
        .map(|p| Vertex {
            POSITION: p,
            ..Vertex::zeroed()
        })
        .collect();
        geometry::Geometry::new(
            vertices,
            vec![
                0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 4, 7, 0, 7, 3, 1, 2, 6, 1, 6, 5, 0, 1, 5, 0,
                5, 4, 3, 7, 6, 3, 6, 2,
            ],
            0,
        )
    }
    #[test]
    fn threaded_boundary_bvh_preserves_triangles_and_prunes_large_mesh() {
        // An 81,920-triangle closed boundary, spread across disjoint cubes.
        // The ray only visits one cube; a triangle scan visits all of them.
        let mesh = cube();
        let original: Vec<_> = mesh.indices.chunks_exact(3).map(|i|
            [i[0], i[1], i[2]].map(|v| Vec3::from_array(mesh.vertices[v as usize].POSITION))).collect();
        let mut triangles = Vec::new();
        for i in 0..6826 {
            for t in &original {triangles.push(t.map(|p| p + Vec3::new(i as f32 * 3., 0., 0.)));}
        }
        for i in 0..2 {
            let offset = Vec3::new(21000. + i as f32 * 3., 0., 0.);
            let p = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z].map(|p| p + offset);
            for t in [[0,2,1], [0,1,3], [0,3,2], [1,2,3]] {triangles.push(t.map(|i| p[i]));}
        }
        assert_eq!(triangles.len(), 81_920);
        let mut words = vec![0; 4];
        boundary_bvh(&mut words, &mut triangles);
        let vec3 = |at| Vec3::from_array([0, 1, 2].map(|i| f32::from_bits(words[at+i])));
        let mut node = 4;
        let mut visited = 0;
        let mut leaves = 0;
        while node < words.len() {
            let escape = words[node+3] as usize;
            assert!(escape > node && escape <= words.len());
            let lo = vec3(node); let hi = vec3(node+4);
            if lo.x <= 0. && hi.x >= 0. && lo.y <= 0. && hi.y >= 0. && hi.z >= -2. {
                let count = words[node+7] as usize;
                if count == 0 {node += vork_slang::registry::MEDIUM_BVH_WORDS; continue;}
                visited += count;
                leaves += 1;
                for triangle in (node+vork_slang::registry::MEDIUM_BVH_WORDS..escape).step_by(9) {
                    for p in [vec3(triangle), vec3(triangle+3), vec3(triangle+6)] {
                        assert!(p.cmpge(lo).all() && p.cmple(hi).all());
                    }
                }
            }
            node = escape;
        }
        assert!(leaves > 0);
        assert!(visited < 100, "{visited} triangle candidates for {} triangles", triangles.len());
        // Every payload is retained exactly once, including winding.
        let mut rebuilt = Vec::new();
        let mut node = 4;
        while node < words.len() {
            let count = words[node+7] as usize;
            if count == 0 {node += vork_slang::registry::MEDIUM_BVH_WORDS; continue;}
            for i in 0..count {let t=node+vork_slang::registry::MEDIUM_BVH_WORDS+i*9;rebuilt.push([vec3(t),vec3(t+3),vec3(t+6)]);}
            node = words[node+3] as usize;
        }
        assert_eq!(rebuilt, triangles);
    }
    #[test]
    fn open_and_inconsistently_oriented_volume_boundaries_are_rejected() -> Result<()> {
        let mut mesh = cube();
        boundary_triangles(&mesh)?;
        mesh.indices.swap(0, 1);
        let error = boundary_triangles(&mesh).unwrap_err().to_string();
        assert!(error.contains("edge 2 [0.5, 0.5, -0.5] -> 0 [-0.5, -0.5, -0.5]"), "{error}");
        assert!(error.contains("reverse one face"), "{error}");
        mesh.indices.swap(0, 1);
        mesh.indices.truncate(mesh.indices.len() - 3);
        let error = boundary_triangles(&mesh).unwrap_err().to_string();
        assert!(error.contains("edge 3 [-0.5, 0.5, -0.5] -> 2 [0.5, 0.5, -0.5]"), "{error}");
        assert!(error.contains("close the hole"), "{error}");
        Ok(())
    }

    #[test]
    fn uv_sphere_boundary_drops_collapsed_pole_faces() -> Result<()> {
        let (segments, rings) = (8, 4);
        let stride = segments + 1;
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for row in 0..=rings {
            let latitude = std::f32::consts::PI * row as f32 / rings as f32;
            for column in 0..=segments {
                let longitude = std::f32::consts::TAU * (column % segments) as f32 / segments as f32;
                let position = match row {
                    0 => [0., -1., 0.],
                    r if r == rings => [0., 1., 0.],
                    _ => [latitude.sin() * longitude.cos(), -latitude.cos(), -latitude.sin() * longitude.sin()],
                };
                vertices.push(Vertex { POSITION: position, ..Vertex::zeroed() });
                if row < rings && column < segments {
                    let a = row * stride + column;
                    indices.extend([a, a + stride, a + stride + 1, a, a + stride + 1, a + 1]);
                }
            }
        }
        let mut mesh = geometry::Geometry::new(vertices, indices, 0);
        assert_eq!(boundary_triangles(&mesh)?.len(), (2 * segments * (rings - 1)) as usize);
        // Remove a genuine pole face and leave its collapsed neighbour in place.
        mesh.indices.drain(..3);
        assert!(boundary_triangles(&mesh).unwrap_err().to_string().contains("close the hole"));
        Ok(())
    }

    #[test]
    fn collinear_faces_cannot_supply_boundary_edges() -> Result<()> {
        let mut mesh = cube();
        mesh.vertices.push(Vertex { POSITION: [0., -0.5, -0.5], ..Vertex::zeroed() });
        mesh.indices.extend([0, 8, 1]);
        assert_eq!(boundary_triangles(&mesh)?.len(), 12);
        mesh.indices = vec![0, 8, 1];
        let error = boundary_triangles(&mesh).unwrap_err().to_string();
        assert!(error.contains("no nonzero-area triangles"), "{error}");
        assert!(error.contains("edge 0 [-0.5, -0.5, -0.5] -> 8 [0.0, -0.5, -0.5]"), "{error}");
        Ok(())
    }
    fn boundary_fixture(builder: &str, mut options: serde_json::Value) -> geometry::Geometry {
        static FIXTURES:std::sync::OnceLock<serde_json::Value>=std::sync::OnceLock::new();
        let cases=FIXTURES.get_or_init(||serde_json::from_str(include_str!("../tests/fixtures/boundary-meshes.json")).unwrap());
        let data=include_bytes!("../tests/fixtures/boundary-meshes.bin");
        options["name"]="test".into();
        let item=cases.as_array().unwrap().iter().find(|v|v["shape"]==builder && v["options"]==options)
            .unwrap_or_else(||panic!("missing authored boundary fixture: {builder} {options}"));
        let at=|field:&str|item[field].as_u64().unwrap() as usize;
        let start=at("offset");let count=at("count");
        let vertices=data[start..start+count*12].chunks_exact(12).map(|row|Vertex {
            POSITION:std::array::from_fn(|i|f32::from_le_bytes(row[i*4..i*4+4].try_into().unwrap())),
            ..Vertex::zeroed()
        }).collect();
        let start=at("indices_offset");let count=at("indices_count");
        let indices=data[start..start+count*4].chunks_exact(4).map(|v|u32::from_le_bytes(v.try_into().unwrap())).collect();
        geometry::Geometry::new(vertices,indices,0)
    }

    #[test]
    fn closed_authored_meshes_are_exact_volume_boundaries() {
        use serde_json::json;
        for r in [1., 6e6] {
            for segments in [3, 4, 7, 16, 31, 32] {
                for rings in [2, 3, 8] {
                    for (builder, options) in [
                        ("box", json!({"size":[r,2.*r,3.*r]})),
                        (
                            "sphere",
                            json!({"radius":r,"segments":segments,"rings":rings}),
                        ),
                        (
                            "cylinder",
                            json!({"radius":r,"height":3.*r,"segments":segments}),
                        ),
                        (
                            "cone",
                            json!({"radius":r,"height":3.*r,"segments":segments}),
                        ),
                        (
                            "torus",
                            json!({"radius":r,"tube":r/4.,"segments":segments,"rings":rings+1}),
                        ),
                        (
                            "capsule",
                            json!({"radius":r,"height":3.*r,"segments":segments,"rings":rings}),
                        ),
                        (
                            "capsule",
                            json!({"radius":r,"height":2.*r,"segments":segments,"rings":rings}),
                        ),
                        (
                            "extrude",
                            json!({"outline":[[0.,0.],[r,0.],[r,r],[0.,r]],"depth":r}),
                        ),
                    ] {
                        boundary_triangles(&boundary_fixture(builder, options.clone()))
                            .unwrap_or_else(|e| panic!("{builder} {options}: {e}"));
                    }
                    for mut profile in [
                        vec![[0., r], [r, 0.], [0., -r]],
                        vec![[r, 0.], [2. * r, 0.], [2. * r, r], [r, r], [r, 0.]],
                    ] {
                        for _ in 0..2 {
                            let options = json!({"profile":profile,"segments":segments});
                            boundary_triangles(&boundary_fixture("revolve", options.clone()))
                                .unwrap_or_else(|e| panic!("revolve {options}: {e}"));
                            profile.reverse();
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn authored_open_rims_and_real_cracks_still_fail() {
        use serde_json::json;
        for (builder, options) in [
            ("grid", json!({})),
            (
                "revolve",
                json!({"profile":[[1.,1.],[1.,-1.]],"segments":7}),
            ),
        ] {
            assert!(boundary_triangles(&boundary_fixture(builder, options)).is_err());
        }
        let mut mesh = boundary_fixture("sphere", json!({"segments":7,"rings":3}));
        // Move just one UV seam vertex by a representable amount, leaving an authored crack.
        mesh.vertices[8].POSITION[2] += 1e-7;
        assert!(boundary_triangles(&mesh).is_err());
    }
}



impl super::Installed {
    pub(crate) fn certify_inputs(
        &self, scene: &v2::Scene, plan: &animation::Plan, medium_base: u32, table: &mut [u32],
    ) -> Result<(Vec<(String, u32)>, Vec<crate::dense::Certificate>)> {
        let mut destinations = Vec::new();
        let mut certificates = Vec::new();
        let times = bound::certification_times(scene);
        let animated = crate::materials::animated_inputs(scene)?;
        let copies = self.instances.names.iter().map(|(name, (_, base))| (name, *base, 0.))
            .chain(self.inputs.iter().filter(|(_, _, _, time)| *time != 0.)
                .map(|(name, base, _, time)| (name, *base as u32, *time)));
        for (name, base, offset) in copies {
            let (program, inputs) = &self.instances.programs[name];
            let (proof, proof_slots) = grid_proof_words(program, inputs, &animated.get(name).cloned().unwrap_or_default())?;
            let mut grids = Vec::new();
            for field in &program.inputs.fields {
                if !matches!(field.ty, vork_slang::Type::FloatGrid | vork_slang::Type::VectorGrid) { continue; }
                let Some(v2::Input::Grid(binding)) = scene.materials[name].inputs.get(&field.name) else { continue; };
                if scene.buffers[&binding.grid].dims.is_none() { continue; }
                let slot = inputs[field.offset];
                destinations.push((binding.grid.clone(), medium_base + base + slot + 4));
                grids.push((binding.grid.clone(), proof_slots[&field.name]));
            }
            if let Some(&(bounds, world)) = self.instances.domains.get(name) {
                if let Some(ceiling) = scene.materials[name].extinction_majorant {
                    table[base as usize - MEDIUM_TRACKING_BOUND_BACK] = ceiling.to_bits();
                    continue;
                }
                let start = (medium_base + base) as usize;
                let ranges = plan.medium_input_ranges(start..start + program.inputs.words, times, offset);
                let majorant = bound::certify(program, &proof, &ranges, bounds, world, times)
                    .with_context(|| if world.is_none() { "carrier has no certified world-space extent over its motion" } else { "finite carrier domain" })
                    .with_context(|| format!("medium shader {:?} (material {name:?}): cannot certify extinction majorant; use supported shader operations", scene.materials[name].program))?;
                table[base as usize - MEDIUM_TRACKING_BOUND_BACK] = majorant.to_bits();
                if !grids.is_empty() {
                    certificates.push(crate::dense::Certificate {
                        program: program.clone(), words: proof, ranges, grids,
                        destination: medium_base + base - MEDIUM_TRACKING_BOUND_BACK as u32, bounds, world, times,
                    });
                }
            }
        }
        Ok((destinations, certificates))
    }
}

/// The certificate consumes grid ranges, never voxel payloads. Remap only its
/// private resource handles to compact metadata; GPU input addresses stay intact.
/// A dense grid's metadata is its published header. A sparse grid's is the same
/// record holding the range of every stored value, background included, which
/// loading found once and packed after the payload: its
/// trilinear read is a convex combination of stored values, widened here by
/// the rounding of that eight-term f32 sum.
fn grid_proof_words(program:&vork_slang::MediumProgram,inputs:&[u32],dynamic:&std::collections::BTreeSet<String>)->Result<(Vec<Option<u32>>,BTreeMap<String,usize>)> {
    let mut words=program.inputs.varying_words(&inputs[..program.inputs.words],dynamic);
    let mut slots=BTreeMap::new();
    for field in &program.inputs.fields {
        if !matches!(field.ty,vork_slang::Type::FloatGrid|vork_slang::Type::VectorGrid) {continue;}
        let source=inputs[field.offset] as usize;
        let slot=words.len();
        words[field.offset]=Some(slot as u32);
        if inputs.get(source)==Some(&u32::MAX) {
            words.extend(inputs[source..source+6].iter().copied().map(Some));
        } else {
            let length=*inputs.get(source).context("grid input address out of bounds")? as usize;
            let range=inputs.get(source+1+length..source+3+length).context("grid range out of bounds")?;
            let (lo,hi)=(f32::from_bits(range[0]),f32::from_bits(range[1]));
            let (lo,hi)=sparse_sample_range(lo,hi);
            words.extend([u32::MAX,0,0,0,lo.to_bits(),hi.to_bits()].map(Some));
        }
        slots.insert(field.name.clone(),slot);
    }
    Ok((words,slots))
}

// Eight terms, each with three multiplies, then eight accumulated additions.
// The relative allowance covers normal rounding; an absolute term per operation
// also encloses gradual underflow and backends that flush tiny results to zero.
// Compute the allowance in f64 and round both endpoints outward in f32.
fn sparse_sample_range(lo:f32,hi:f32)->(f32,f32) {
    let rounding=16.*f32::EPSILON as f64*(lo.abs().max(hi.abs()) as f64)
        +32.*f32::MIN_POSITIVE as f64;
    (((lo as f64-rounding) as f32).next_down(),((hi as f64+rounding) as f32).next_up())
}

#[cfg(test)]
mod sparse_range_tests {
    use super::*;

    #[test]
    fn amplified_subnormal_sparse_sample_stays_below_certificate()->Result<()> {
        let abi=vork_slang::Abi {aov_count:0,context:vork_slang::Abi::spec_context(),closure:vork_slang::openpbr_fields()};
        let source="import std.grid; struct Inputs {FloatGrid density;}; MediumCoefficients medium(MediumContext c,Inputs i) {MediumCoefficients m={}; m.absorption=float3(sample_grid(i.density,c.position)*1e38);return m;}";
        let program=vork_slang::Compiler::discover().compile_medium(&abi,source,std::path::Path::new("subnormal-range.slang"),"subnormalrange")?;
        let value=f32::from_bits(7);
        let mut inputs=vec![0;program.inputs.words];
        inputs[0]=1;
        inputs[program.inputs.fields[0].offset]=inputs.len() as u32;
        // Empty payload followed by the cached stored-value range.
        inputs.extend([0,value.to_bits(),value.to_bits()]);
        let (words,_)=grid_proof_words(&program,&inputs,&Default::default())?;
        let bound=program.extinction_majorant(&abi,&words,[[-1.,1.];3],[0.,1.])?;
        let half=std::hint::black_box(0.5f32);
        let mut sample=0f32;
        for _ in 0..8 {sample+=value*half*half*half;}
        assert!(sample>value,"witness must preserve subnormal rounding");
        assert!(sample*1e38<=bound,"amplified sparse sample exceeds certificate");
        Ok(())
    }
}

impl super::Installed {
    pub(crate) fn prepare_point_work(&mut self,scene:&v2::Scene)->Result<()> {
        let animated=crate::materials::animated_inputs(scene)?;
        let bounded=&mut self.instances;
            for (name,(program,inputs)) in &bounded.programs {
                if scene.materials[name].program == "std/height_fog" {continue;}
                let dynamic=animated.get(name).cloned().unwrap_or_default();
                let words=program.inputs.varying_words(&inputs[..program.inputs.words],&dynamic);
                let work=program.bounded_work_for_inputs(&programs::abi(),&words)
                    .with_context(||format!("medium program {:?} (material {name:?}) has no bounded callback work proof; use a bounded physical coefficient program, or render the volume externally",scene.materials[name].program))?;
                self.native.point_work=self.native.point_work.max(work);
            }
        Ok(())
    }
}

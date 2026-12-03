//! Installed Slang dispatches over retained named-buffer pages. Queue submission
//! and the simulation cursor share one lock, so frame slots cannot race state.
use crate::buffers::{AttributeBinding, ProgramBuffers};
use crate::*;
use ::vork_scene::v2::{self, ComputeSchedule};
use std::{collections::BTreeSet, fmt::Write as _, sync::{Arc, Mutex}};

pub(crate) type InputSampler<'a> = dyn FnMut(&mut wgpu::CommandEncoder, ComputeSchedule, &vork_time::Request) -> Result<()> + 'a;

pub(crate) const CONTEXT_BINDINGS: &str = "struct VorkTick { uint frame; float time; float dt; uint reserved; };\n[[vk::binding(0,0)]] ConstantBuffer<VorkTick> vork_tick;\nstruct VorkOffset { uint4 value; };\n[[vk::binding(1,0)]] ConstantBuffer<VorkOffset> vork_offset;\n";

// Integer exponent checks remain valid under native fast-math compilation.
pub(crate) const FINITE_WGSL: &str = r#"
fn finite_f32(v:f32)->bool {return (bitcast<u32>(v) & 0x7f800000u)!=0x7f800000u;}
fn finite3(v:vec3<f32>)->bool {return all((bitcast<vec3<u32>>(v) & vec3<u32>(0x7f800000u))!=vec3<u32>(0x7f800000u));}
fn finite4(v:vec4<f32>)->bool {return all((bitcast<vec4<u32>>(v) & vec4<u32>(0x7f800000u))!=vec4<u32>(0x7f800000u));}
"#;

pub(crate) struct PreparedProgram {
    pub artifact:vork_slang::ComputeProgram,
    #[cfg(test)]
    pub header:String,
    #[cfg(test)]
    native_pages:String,
    pub native_header:String,
    pub origin:std::path::PathBuf,
    pub identity:vork_slang::InputIdentity,
    pub input_binding:u32,
    key:blake3::Hash,
    used:BTreeSet<u32>,
    writable_pages:BTreeSet<u32>,
    layout:Vec<[u32;4]>,
    uniform_layout: bool,
    implicit:Vec<GeometryInputBinding>,
}
pub(crate) type Prepared=std::collections::BTreeMap<(String,Option<String>),PreparedProgram>;
#[cfg(test)]
pub(crate) fn prepare(r:&Renderer,source:&v2::Scene,base:&std::path::Path,attributes:Option<&ProgramBuffers>,sources:&[Option<&v2::Node>])->Result<Prepared> {
    prepare_with_packed(r,source,base,attributes,sources,&BTreeSet::new())
}
pub(crate) fn prepare_with_packed(r:&Renderer,source:&v2::Scene,base:&std::path::Path,attributes:Option<&ProgramBuffers>,sources:&[Option<&v2::Node>],packed:&BTreeSet<String>)->Result<Prepared> {
    if !source.programs.values().any(|program|program.is_compute()) {return Ok(Default::default());}
    let named=attributes.context("compute requires named buffers")?;
    let recorded = source.take_destinations();
    let mut geometry=std::collections::BTreeMap::new();
    for node in sources.iter().flatten() {
        if let v2::NodeKind::Mesh {geometry:name,..}=&node.kind {
            let Some(shape)=source.geometry.get(name).filter(|shape|crate::computed_geometry::dynamic(source,shape)) else {continue;};
            if geometry.contains_key(name) {continue;}
            let names:BTreeSet<String>=shape.attributes.values().chain(shape.widths.iter()).chain(shape.count.iter()).chain(shape.ids.iter()).chain(shape.status.iter().map(|s| &s.buffer)).cloned().collect();
            let (programs,state)=geometry_solver_dependencies(source,names.clone());
            let plan=private_geometry_plan(named,&state,&names,recorded)?;
            geometry.insert(name.clone(),(programs,plan.buffers));
        }
    }
    let global=global_solver_consumers(source,sources);
    let mut prepared=Prepared::new();
    for (name,material,program) in source.compute_materials() {
        if global.contains(name) || !geometry.values().any(|(programs,_)|programs.contains(name)) {
            prepared.insert((name.clone(),None),prepare_program(r,source,base,named,named,None,false,material,program)?);
        }
    }
    for (geometry,(programs,buffers)) in &geometry {
        // Global consumers compile without a geometry header: they cannot read
        // predecessor pages or per-object constants. Share only whole closures.
        if programs.is_subset(&global) { continue; }
        for name in programs {
            let material = &source.materials[name];
            prepared.insert((name.clone(),Some(geometry.clone())),prepare_program(r,source,base,named,buffers,Some(&source.geometry[geometry]),packed.contains(geometry),material,&source.programs[&material.program])?);
        }
    }
    Ok(prepared)
}
/// Declarations only: stage discovery checks the whole module, while only a
/// compute installation supplies implementations and resource bindings.
pub(crate) fn stage_declarations(scene:&v2::Scene, material:&v2::Material)->Result<String> {
    fn accessor(header:&mut String,name:&str,kind:v2::BufferType)->Result<&'static str> {
        let ty=match kind {
            v2::BufferType::F32=>"float",v2::BufferType::I32=>"int",v2::BufferType::U32=>"uint",
            v2::BufferType::Vec2=>"float2",v2::BufferType::Vec3=>"float3",v2::BufferType::Vec4=>"float4",
            v2::BufferType::Ivec2=>"int2",v2::BufferType::Ivec3=>"int3",v2::BufferType::Ivec4=>"int4",v2::BufferType::Uvec2=>"uint2",v2::BufferType::Uvec3=>"uint3",v2::BufferType::Uvec4=>"uint4",v2::BufferType::Mat4=>"VorkMat4",
        };
        if ty=="VorkMat4" && !header.contains("struct VorkMat4") {header.push_str("#ifndef VorkMat4_DEFINED\n#define VorkMat4_DEFINED\nstruct VorkMat4 {float4 c0;float4 c1;float4 c2;float4 c3;};\n#endif\n");}
        writeln!(header,"#ifndef {name}_count\nextern static const uint {name}_count; {ty} {name}_load(uint i);\n#endif")?;
        Ok(ty)
    }
    let program = &scene.programs[&material.program];
    if !program.is_compute() {return Ok(String::new());}
    let mut header=String::new();
    for (alias,buffer) in material.buffer_inputs() {
        let kind=scene.buffers[buffer].element_type;
        let ty=accessor(&mut header,alias,kind)?;
        let writable = scene.compute_binding_writable(program, buffer);
        if writable {
            if alias=="fluid_status" {header.push_str("#define VORK_FLUID_STATUS_BOUND 1\n");}
            writeln!(header,"void {alias}_store(uint i,{ty} value);")?;
        }
        accessor(&mut header,&format!("previous_{alias}"),kind)?;
        if scene.buffers[buffer].dims.is_some() {writeln!(header,"#ifndef {alias}_count\nextern static const uint3 {alias}_dims;\n#endif")?;}
        if !writable { continue; }
        if matches!(kind,v2::BufferType::F32|v2::BufferType::U32) {
            writeln!(header,"{ty} {alias}_atomic_add(uint i,{ty} value);")?;
        }
        if kind==v2::BufferType::U32 {
            for operation in ["sub","min","max","and","or","xor","exchange"] {
                writeln!(header,"uint {alias}_atomic_{operation}(uint i,uint value);")?;
            }
            writeln!(header,"uint {alias}_atomic_compare_exchange(uint i,uint expected,uint desired);")?;
        }
    }
    // Use one of this kernel's actual geometry contexts to type-check its
    // unused body. Installation still compiles every referenced context.
    let name=scene.materials.iter().find_map(|(name,m)|std::ptr::eq(m,material).then_some(name));
    if let Some(geometry)=name.and_then(|name|scene.geometry.values().find(|geometry| {
        let names=geometry.attributes.values().chain(geometry.widths.iter()).chain(geometry.count.iter())
            .chain(geometry.ids.iter()).chain(geometry.status.iter().map(|s| &s.buffer)).cloned().collect();
        geometry_solver_dependencies(scene,names).0.contains(name)
    })) {
        for (index,(semantic,buffer)) in geometry.attributes.iter().enumerate() {
            let kind=scene.buffers[buffer].element_type;
            accessor(&mut header,&format!("geometry_attribute_{index}"),kind)?;
            if matches!(semantic.as_str(),"POSITION"|"NORMAL"|"TANGENT")
                || ["TEXCOORD_","COLOR_","JOINTS_","WEIGHTS_"].iter().any(|prefix|
                    semantic.strip_prefix(*prefix).is_some_and(|index|!index.is_empty() && index.bytes().all(|c|c.is_ascii_digit()))) {
                accessor(&mut header,&format!("geometry_{semantic}"),kind)?;
            }
        }
        for (alias,buffer) in [("width",&geometry.widths),("id",&geometry.ids),("count",&geometry.count)] {
            if let Some(buffer)=buffer {accessor(&mut header,&format!("geometry_{alias}"),scene.buffers[buffer].element_type)?;}
        }
        header.push_str("extern static const uint geometry_attribute_count; extern static const uint geometry_vertex_capacity; uint geometry_vertex_count(); uint geometry_source_vertex(uint i);\n");
    }
    header.push_str("uint geometry_vertex_count(Geometry g); uint geometry_object_id(Geometry g); uint geometry_source_vertex_load(Geometry g,uint i); uint geometry_triangle_count(Geometry g); float3 geometry_POSITION_load(Geometry g,uint i); float3 geometry_NORMAL_load(Geometry g,uint i); uint3 geometry_triangle_load(Geometry g,uint i); float3 geometry_to_world(Geometry g,float3 p); float3 geometry_rest_position(Geometry g,uint i); float3 geometry_skin_point(Geometry g,uint joint,float3 p);\n");
    Ok(header)
}

// Each binding has two uint4 records followed (after all binding records) by
// its span table. Page slots are dense within the resource class.
#[derive(Default)]
struct BindingTable {
    records: Vec<[u32; 4]>,
    spans: Vec<[u32; 4]>,
}

impl BindingTable {
    fn add(&mut self, layout: &AttributeBinding, dims: Option<[u32; 3]>, pages: &BTreeSet<u32>) -> Result<usize> {
        layout.count.checked_mul(layout.width).context("compute binding exceeds u32 word addressing")?;
        let record = self.records.len();
        let [x,y,z] = dims.unwrap_or_default();
        self.records.push([x,y,z,layout.count]);
        self.records.push([self.spans.len().try_into()?,layout.spans.len().try_into()?,0,0]);
        if let [span] = layout.spans.as_slice() {
            let slot = pages.iter().position(|page| *page == span.page).context("missing compute page")?;
            // A contiguous column has no indirect span lookup.
            self.records[record+1] = [span.offset, 0, slot.try_into()?, span.count*layout.width];
            return Ok(record);
        }
        for span in &layout.spans {
            let slot = pages.iter().position(|page| *page == span.page).context("missing compute page")?;
            self.spans.push([span.first * layout.width, (span.first + span.count) * layout.width,
                span.offset, slot.try_into()?]);
        }
        Ok(record)
    }

    fn finish(mut self) -> Result<Vec<[u32;4]>> {
        let base: u32 = self.records.len().try_into()?;
        for record in self.records.iter_mut().skip(1).step_by(2) {
            if record[1] != 0 {
                record[0] = record[0].checked_add(base).context("compute span table too large")?;
            }
        }
        self.records.append(&mut self.spans);
        if self.records.is_empty() {self.records.push([0;4]);}
        Ok(self.records)
    }
}

fn address_header(header: &mut String, name: &str, record: usize) -> Result<()> {
    writeln!(header,"property uint {name}_count {{get {{return vork_binding_record({record}u).w;}}}}")?;
    writeln!(header,"uint2 _vork_{name}_address(uint word) {{return vork_binding_address({}u,word);}}",record+1)?;
    Ok(())
}

fn load_header(header:&mut String, name:&str, address:&str, reader:&str) -> Result<()> {
    writeln!(header,"uint _vork_{name}_load(uint word) {{return {reader}(_vork_{address}_address(word));}}")?;
    Ok(())
}

fn atomic_accessors(header:&mut String, name:&str, ty:v2::BufferType) -> Result<()> {
    if ty==v2::BufferType::U32 {
        for (opcode,op) in vork_slang::COMPUTE_ATOMICS.iter().enumerate() {
            let (params,args)=if *op=="compare_exchange" {("uint expected,uint desired","expected,desired")} else {("uint value","value,0u")};
            let missing=if *op=="min" {"0xffffffffu"} else {"0u"};
            writeln!(header,"uint {name}_atomic_{op}(uint i,{params}) {{if(i>={name}_count) return {missing}; return vork_page_atomic(_vork_{name}_address(i),{opcode}u,{args});}}")?;
        }
    } else if ty==v2::BufferType::F32 {
        writeln!(header,"float {name}_atomic_add(uint i,float value) {{if(i>={name}_count) return 0.; return asfloat(vork_page_atomic(_vork_{name}_address(i),9u,asuint(value),0u));}}")?;
    }
    Ok(())
}

fn prepare_program(r:&Renderer,source:&v2::Scene,base:&std::path::Path,named:&ProgramBuffers,attributes:&ProgramBuffers,geometry:Option<&v2::Geometry>,packed:bool,material:&v2::Material,program:&v2::Program)->Result<PreparedProgram> {
    let name = &material.program;
            let used: BTreeSet<_> = material.buffer_inputs().map(|(_, b)| b)
                .flat_map(|b| attributes.bindings[b].spans.iter().map(|s| s.page))
                .collect();
            let storage_limit=crate::pipelines::scalar_storage_limit(&r.device.limits(),r.adapter_info.backend==wgpu::Backend::Metal,2);
            ensure!(
                used.len() as u32 <= storage_limit,
                crate::gpu_memory::device_limit(format_args!("compute {name}"), format_args!("{} storage buffer pages",used.len()), format_args!("{} storage bindings",storage_limit), "reduce compute buffer pool sizes or the number of input buffers")
            );
            let writes = || material.buffer_inputs().map(|(_, b)| b).filter(|b| source.compute_binding_writable(program, b));
            let writable_pages: BTreeSet<_> = writes()
                .flat_map(|name| attributes.bindings[name].spans.iter().map(|span| span.page)).collect();
            let atomic_pages: BTreeSet<_> = writes()
                .filter(|name| matches!(source.buffers[*name].element_type, v2::BufferType::U32 | v2::BufferType::F32))
                .flat_map(|name| attributes.bindings[name].spans.iter().map(|span| span.page)).collect();
            let mut header = String::from(CONTEXT_BINDINGS);
            let mut table=BindingTable::default();
            header.push_str(vork_slang::COMPUTE_PAGE_INTERFACE);
            for (binding,buffer) in material.buffer_inputs() {
                let dims=source.buffers[buffer].dims;
                let record=table.add(&attributes.bindings[buffer],dims,&used)?;
                address_header(&mut header,binding,record)?;
                if dims.is_some() {writeln!(header,"property uint3 {binding}_dims {{get {{return vork_binding_record({record}u).xyz;}}}}")?;}
                load_header(&mut header,binding,binding,"vork_page_read")?;
                let writable=source.compute_binding_writable(program,buffer);
                if writable {
                    writeln!(header,"void _vork_{binding}_store(uint word,uint value) {{vork_page_write(_vork_{binding}_address(word),value);}}")?;
                    atomic_accessors(&mut header,binding,source.buffers[buffer].element_type)?;
                    if binding=="fluid_status" {header.push_str("#define VORK_FLUID_STATUS_BOUND 1\n");}
                }
                typed_element_accessors(&mut header,binding,source.buffers[buffer].element_type,writable)?;
            }
            let mut implicit=geometry_input_header(&mut header,source,geometry,packed,named,material,&used,used.len() as u32+4,&mut table)?;
            let input_binding=used.len() as u32+4+implicit.len() as u32;
            let contiguous=table.spans.is_empty();
            let mut layout=table.finish()?;
            let uniform_layout=layout.len() <= UNIFORM_LAYOUT_RECORDS;
            if uniform_layout {layout.resize(UNIFORM_LAYOUT_RECORDS,[0;4]);}
            let (text, origin) = programs::program_source(base, name, program)?;
            let compiler=vork_slang::Compiler::discover();
            let key = blake3::hash(
                format!(
                    "compute-runtime-dispatch:{}:{}:{}:{header}:{text}",
                    programs::admit(&|key|r.disk_cache.path("slang-input",1,key),&compiler)?.version(),
                    vork_slang::ABI_VERSION,
                    constants::PROGRAM_WORKGROUP,
                )
                .as_bytes(),
            );
            let abi=programs::abi();
            let inputs=programs::bound_program_identity(&r.disk_cache,&compiler,&abi,&text,&origin,&header)?;
            let compiler=compiler.with_identity(&inputs);
            let mut artifact: vork_slang::ComputeProgram = programs::cached(
                r,
                key,
                &compiler,
                &abi, &text, &origin,
                |compiler| {
                    compiler.compile_compute(
                        &text,
                        &origin,
                        &header,
                        constants::PROGRAM_WORKGROUP,
                    )
                },
            )?;
    let history_pages: BTreeSet<_> = material.buffer_inputs().map(|(_, name)| name).enumerate()
        .filter(|(column,_)| artifact.previous_columns.contains(&(*column as u32)))
        .flat_map(|(_,name)| attributes.bindings[name].spans.iter().map(|span|span.page))
        .collect();
    implicit.retain(|entry| !matches!(entry.input, GeometryInput::Previous(page) if !history_pages.contains(&page)));
    let physical = ComputePages::new(&used,&writable_pages,&atomic_pages,&implicit,uniform_layout,contiguous);
    artifact.wgsl.push_str(&physical.wgsl());
    let native_header = if artifact.queries.is_empty() {
        String::new()
    } else {
        let native=header.replacen(vork_slang::COMPUTE_PAGE_INTERFACE,&physical.slang(),1);
        artifact.slang=artifact.slang.replacen(&header,&native,1);
        native
    };
    Ok(PreparedProgram {artifact,#[cfg(test)] header,#[cfg(test)] native_pages:physical.slang(),native_header,origin,identity:inputs,key,used,writable_pages,layout,uniform_layout,implicit,input_binding})
}

pub(crate) fn writes_buffer(scene: &v2::Scene, name: &str) -> bool {
    scene.take_destinations().contains(name) || scene.compute_materials().any(|(_, m, p)| scene.compute_binding_writable(p, name) && m.buffer_inputs().any(|(_, b)| b == name))
}

/// Allocate evaluated inputs only for entries that actually read them.
pub(crate) fn predecessor_geometries(prepared: &Prepared) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for ((_, geometry), program) in prepared {
        let Some(geometry) = geometry else { continue; };
        let mut shader = program.artifact.wgsl.clone();
        if !program.artifact.inputs.fields.is_empty() {
            writeln!(shader, "@group(0) @binding({}) var<storage,read> vork_compute_inputs:array<u32>; fn vork_material_word(i:u32)->u32{{return vork_compute_inputs[i];}}", program.input_binding)?;
        }
        let used = used_compute_bindings(&shader)?;
        if program.implicit.iter().any(|binding| used.contains(&binding.binding)
            && matches!(binding.input, GeometryInput::Predecessor(_))) {
            names.insert(geometry.clone());
        }
    }
    Ok(names)
}
/// Named tables use the same reflected entry bindings as predecessor columns.
pub(crate) fn reference_geometries(scene: &v2::Scene, prepared: &Prepared) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
    let mut names = BTreeSet::new();
    let mut rest_positions = BTreeSet::new();
    for ((program_name, _), program) in prepared {
        let mut shader = program.artifact.wgsl.clone();
        if !program.artifact.inputs.fields.is_empty() {
            writeln!(shader, "@group(0) @binding({}) var<storage,read> vork_compute_inputs:array<u32>; fn vork_material_word(i:u32)->u32{{return vork_compute_inputs[i];}}", program.input_binding)?;
        }
        let used = used_compute_bindings(&shader)?;
        if program.implicit.iter().any(|binding| used.contains(&binding.binding)
            && matches!(binding.input, GeometryInput::Reference)) {
            let targets = scene.materials.get(program_name).into_iter()
                .flat_map(|material| material.inputs.values()).filter_map(|input| match input {
                    v2::Input::Geometry(binding) => Some(binding.geometry.clone()), _ => None,
                });
            if program.artifact.reads_rest_positions {
                rest_positions.extend(targets.clone());
            }
            names.extend(targets);
        }
    }
    Ok((names, rest_positions))
}
pub(crate) fn writes_instance_attributes(scene: &v2::Scene, node: &v2::Node, columns: &[&str]) -> bool {
    matches!(&node.kind,v2::NodeKind::Mesh {instances:Some(inst),..} if inst.attributes.iter()
        .any(|(key,name)|columns.contains(&key.as_str()) && writes_buffer(scene,name)))
}
pub(crate) fn spatial_instances(scene: &v2::Scene, node: &v2::Node) -> bool {
    writes_instance_attributes(scene,node,&["TRANSLATION","ROTATION","SCALE"])
}
/// A mesh whose instances a compute program places: it writes their transforms or count
/// on the GPU. Raster, hit shading and native TLAS descriptors share the resulting
/// frame-private object snapshot.
pub(crate) fn places_instances(scene: &v2::Scene, node: &v2::Node) -> bool {
    matches!(&node.kind,v2::NodeKind::Mesh {instances:Some(inst),..} if inst.count.is_some() || inst.ids.as_ref().is_some_and(|ids| writes_buffer(scene,ids)))
        || spatial_instances(scene,node)
}

// State is canonical as a whole: scratch and private ping-pong buffers can
// contain geometry even when only one column is published to a mesh. Never
// split that state into a GPU geometry tier and a partial disk checkpoint.
// Placement-only simulations retain whole-state disk snapshots: those opaque
// bytes are never consumed as CPU geometry or used to construct a draw.
// Named collider inputs are sampled geometry too; their full input history is
// not part of the disk lineage, so those consumers must retain GPU-only state.
fn geometry_checkpoints(scene: &v2::Scene) -> bool {
    scene.simulation.is_some()
        && (scene.geometry.values().any(|g| crate::computed_geometry::dynamic(scene, g))
            || !crate::geometry_reference::names(scene).is_empty())
}

include!("geometry_solver.rs");
include!("geometry_inputs.rs");
include!("compute_pages.rs");

struct Dispatch {
    samples_position: bool,
    queries: bool,
    pipeline: wgpu::ComputePipeline,
    tiles: Vec<(wgpu::BindGroup, [u32; 3])>,
    schedule: ComputeSchedule,
    inputs: Option<(wgpu::Buffer, Vec<u32>, Option<programs::InputAnimation>)>,
    name: String,
    writes_placement: bool,
    writes: Vec<String>,
}
impl Dispatch {
    fn publish(&self, cursor: &mut Cursor) {
        if self.writes_placement { cursor.publish_placement(); }
        for name in &self.writes { cursor.publish_source(name); }
    }
}
pub(crate) struct Compute {
    pub(crate) takes: Option<crate::take_playback::Takes>,
    geometry_inputs: Option<crate::geometry_sampling::Inputs>,
    trace: Option<crate::compute_trace::Queries>,
    dispatches: Vec<Dispatch>,
    geometry_scopes: Vec<GeometryScope>,
    pub(crate) material_buffer_copies: Vec<install::MaterialBufferCopy>,
    previous_state: PreviousState,
    pages: Vec<wgpu::Buffer>,
    /// Placement readers bind the original named namespace, not solver pages.
    named_pages: usize,
    initial: Vec<wgpu::Buffer>,
    previous: Vec<wgpu::Buffer>,
    placement_ranges: Vec<(usize, u64, u64)>,
    device: wgpu::Device,
    timestamp_period: f32,
    simulation: Option<v2::Simulation>,
    simulation_ranges: Vec<(usize, u64, u64)>,
    frame_ranges: Vec<FrameRange>,
    frame_sources: Vec<String>,
    exposure_ranges: Vec<ExposurePage>,
    exposure_placement_ranges: Vec<(usize, u64, u64)>,
    frame_reads_simulation: bool,
    checkpoint_store: disk_cache::Store,
    gpu_only_checkpoints: bool,
    identity: blake3::Hash,
    tick: wgpu::Buffer,
    fps: f32,
    rate: vork_time::Time,
    frames: u32,
    pub(crate) cursor: Mutex<Cursor>,
    instances: Vec<Instance>,
    /// Installed copies from retained source ranges to object-owned material rows.
    material_attributes: Vec<AttributeColumn>,
    attribute_pipeline: Option<wgpu::ComputePipeline>,
    bridge: Option<(
        Option<wgpu::ComputePipeline>,
        wgpu::ComputePipeline,
        u32,
        wgpu::Buffer,
    )>,
}
// Policy limits, never scene appearance controls. Only one checkpoint is staged per request.
const CHECKPOINT_INTERVAL: u32 = 64;
pub(crate) struct Checkpoint {
    pub buffers: Vec<wgpu::Buffer>,
    path: PathBuf,
}
impl Checkpoint {
    pub fn publish(self) {
        let mapped: Vec<_> = self.buffers.iter().map(|buffer|buffer.get_mapped_range(..)).collect();
        let parts: Vec<&[u8]> = mapped.iter().map(|view| &view[..]).collect();
        // Cache disabled/full/unwritable is an optimization miss. Stream the
        // retained pages through the existing checksum/atomic cache writer.
        let _ = disk_cache::write_parts(&self.path, &parts);
        drop(parts);drop(mapped);
        for buffer in self.buffers {buffer.unmap();}
    }
}
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ComputeTimeKey {
    pub(crate) tick: u32,
    frame: u32,
    pose: Vec<u8>,
}
impl ComputeTimeKey {
    pub(crate) fn nominal(tick: u32, frame: u32) -> Self {
        Self { tick, frame, pose: Vec::new() }
    }
    pub(crate) fn append(&self, bytes: &mut Vec<u8>) {
        bytes.extend(self.tick.to_le_bytes());
        bytes.extend(self.frame.to_le_bytes());
        bytes.extend((self.pose.len() as u64).to_le_bytes());
        bytes.extend_from_slice(&self.pose);
    }
}
#[derive(Default)]
pub(crate) struct Cursor {
    #[cfg(test)]
    pub(crate) replay_ticks: u64,
    #[cfg(test)]
    pub(crate) frame_dispatches: u64,
    #[cfg(test)]
    pub(crate) test_legacy_shutter: bool,
    pub(crate) exposure: Option<Exposure>,
    frame: Option<u32>,
    posed_sample: Option<ComputeTimeKey>,
    nominal_pose: Vec<wgpu::Buffer>,
    replay_cost: ReplayCost,
    replay_group: Option<ReplayGroup>,
    simulation: Option<u32>,
    resident: std::collections::VecDeque<(u32, crate::residency::Cache<wgpu::Buffer>)>,
    pub(crate) requested: std::collections::BTreeMap<u32,usize>,
    placement_history: std::collections::BTreeMap<ComputeTimeKey, crate::residency::Cache<wgpu::Buffer>>,
    retention_stride: Option<u32>,
    pub(crate) placement_revision: u64,
    pub(crate) publications: std::collections::BTreeMap<String, u64>,
}
impl Cursor {
    #[cfg(test)]
    pub(crate) fn test_exposure_bytes(&self) -> u64 {
        let exposure = self.exposure.as_ref().unwrap();
        exposure.snapshots.values().flatten().chain(exposure.previous_placement.values())
            .map(wgpu::Buffer::size).sum()
    }

    pub(crate) fn publish_source(&mut self, name: &str) {
        let revision = self.publications.entry(name.into()).or_default();
        *revision = revision.checked_add(1).expect("geometry source revision exhausted");
    }
    fn publish_placement(&mut self) {
        self.placement_revision = self.placement_revision.checked_add(1).expect("placement revision exhausted");
    }
}
#[derive(Clone, Copy)]
pub(crate) enum ExposureRead { Geometry, Frame }
struct ExposureRange {
    offset: u64,
    packed: u64,
    size: u64,
    geometry: bool,
    frame: bool,
}
struct ExposurePage {
    page: usize,
    bytes: u64,
    ranges: Vec<ExposureRange>,
}
pub(crate) struct Exposure {
    snapshots: std::collections::BTreeMap<ComputeTimeKey, Vec<wgpu::Buffer>>,
    previous_placement: std::collections::BTreeMap<ComputeTimeKey, wgpu::Buffer>,
    canonical: ComputeTimeKey,
    presented: Option<ComputeTimeKey>,
}

/// The exposure owns the publication transaction under the scene submission lock.
pub(crate) struct ExposureGuard<'a> {
    compute: &'a Compute,
    queue: &'a wgpu::Queue,
    submitted: bool,
}
impl<'a> ExposureGuard<'a> {
    pub(crate) fn new(compute: &'a Compute, queue: &'a wgpu::Queue) -> Self {
        Self { compute, queue, submitted: false }
    }

    pub(crate) fn submitted(&mut self) { self.submitted = true; }
}
impl Drop for ExposureGuard<'_> {
    fn drop(&mut self) {
        let Ok(mut cursor) = self.compute.cursor.lock() else { return; };
        if let Some(exposure) = cursor.exposure.take() {
            // An interop pass can submit a sample before the encoder reaches
            // its restoration copy. Repair the working pages on an early exit.
            if !self.submitted && !exposure.snapshots.is_empty() && !crate::gpu_memory::is_lost(&self.compute.device) {
                let mut encoder = self.compute.device.create_command_encoder(&Default::default());
                self.compute.copy_exposure_sample(&mut encoder, &exposure, &exposure.canonical, ExposureRead::Frame);
                crate::command_finish::Segments::submit(self.queue, encoder);
            }
            if let Some(key) = exposure.presented {
                self.compute.publish_sample(&mut cursor, &key, &exposure.canonical);
            }
        }
    }
}
#[derive(Default)]
enum ReplayCost {
    #[default]
    Unknown,
    Pending {buffer:wgpu::Buffer,ready:std::sync::mpsc::Receiver<Result<(),wgpu::BufferAsyncError>>,period:f32},
    Measured(Option<f64>),
    /// One tick's GPU time per dispatch, in recording order.
    Dispatches(Arc<[f64]>),
}
impl ReplayCost {
    fn value(&mut self) -> Option<f64> {
        if let Self::Pending {buffer,ready,period}=self {
            match ready.try_recv() {
                Ok(Ok(()))=>{
                    let data=buffer.get_mapped_range(..);let values:Vec<u64>=data.chunks_exact(8).map(|b|u64::from_ne_bytes(b.try_into().expect("8-byte chunk"))).collect();
                    let floor=f64::from(*period)/1e6;
                    // Each dispatch's end timestamp follows the previous one's.
                    let parts=values.windows(2).map(|pair|crate::timing::elapsed_ms(pair[0],pair[1],*period).map(|ms|ms.max(floor)))
                        .collect::<Option<Arc<[f64]>>>();
                    drop(data);buffer.unmap();
                    *self=match parts {
                        Some(parts) if !parts.is_empty() => Self::Dispatches(parts),
                        _ => Self::Measured(None),
                    };
                }
                Ok(Err(_))|Err(std::sync::mpsc::TryRecvError::Disconnected)=>*self=Self::Measured(None),
                Err(std::sync::mpsc::TryRecvError::Empty)=>{}
            }
        }
        match self {Self::Measured(cost)=>*cost,Self::Dispatches(parts)=>Some(parts.iter().sum()),_=>None}
    }
    /// GPU time of each of a tick's `count` dispatches. A measured total
    /// without its parts is shared evenly.
    fn dispatch_ms(&mut self, count: usize) -> Option<Arc<[f64]>> {
        let total=self.value()?;
        match self {
            Self::Dispatches(parts) if parts.len()==count => Some(parts.clone()),
            _ => Some(vec![total/count.max(1) as f64;count].into()),
        }
    }
}
/// Resolve timing for demanded work; mapping starts only after its owning
/// command buffer is submitted. Subsequent normal submissions deliver readiness.
/// Timestamp 0 precedes the first dispatch; timestamp k+1 ends dispatch k.
struct TickProbe {queries:wgpu::QuerySet,resolved:wgpu::Buffer,readback:wgpu::Buffer,count:u32}
impl TickProbe {
    fn new(device:&wgpu::Device,dispatches:usize)->Self {
        let count=dispatches.clamp(1,wgpu::QUERY_SET_MAX_QUERIES as usize-1) as u32+1;
        let bytes=u64::from(count)*8;
        Self {
            queries:device.create_query_set(&wgpu::QuerySetDescriptor {label:Some("simulation tick cost"),ty:wgpu::QueryType::Timestamp,count}),
            resolved:crate::gpu_memory::buffer(device,&wgpu::BufferDescriptor {label:Some("simulation timing resolve"),size:bytes.next_multiple_of(wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT),usage:wgpu::BufferUsages::QUERY_RESOLVE|wgpu::BufferUsages::COPY_SRC,mapped_at_creation:false}),
            readback:crate::gpu_memory::buffer(device,&wgpu::BufferDescriptor {label:Some("simulation timing readback"),size:bytes,usage:wgpu::BufferUsages::COPY_DST|wgpu::BufferUsages::MAP_READ,mapped_at_creation:false}),
            count,
        }
    }
    fn resolve(self,encoder:&mut wgpu::CommandEncoder,period:f32)->ReplayCost {
        encoder.resolve_query_set(&self.queries,0..self.count,&self.resolved,0);
        encoder.copy_buffer_to_buffer(&self.resolved,0,&self.readback,0,u64::from(self.count)*8);
        let (tx,rx)=std::sync::mpsc::channel();
        encoder.map_buffer_on_submit(&self.readback,wgpu::MapMode::Read,..,move |result|{let _=tx.send(result);});
        ReplayCost::Pending {buffer:self.readback,ready:rx,period}
    }
}

/// One paged upload supplies replay clocks and animated numeric inputs. Reusing
/// its source buffer avoids an encoder tracker entry for every tick/pass upload.
struct ReplayUpload {
    buffer: wgpu::Buffer,
    first: u32,
    end: u32,
    stride: u64,
    inputs: Vec<Option<(u64,u64)>>,
}
impl ReplayUpload {
    fn offset(&self, step: u32) -> u64 {u64::from(step-self.first)*self.stride}
}

/// Compare median CPU costs and periodically retry larger groups. Production
/// replay callbacks finish through Segments synchronously (simulation views stream),
/// so this includes native validation and queue publication, not just recording.
struct ReplayGroup {
    tick_ms: Option<f64>,
    gpu_ms: f64,
    ticks: u32,
    target: u32,
    unit_cpu_ms: Option<f64>,
    best_target: u32,
    warming_up: bool,
    observations: Vec<f64>,
    retry_after: u32,
    started: std::time::Instant,
}
impl ReplayGroup {
    fn new(tick_ms: Option<f64>) -> Self {Self {tick_ms,gpu_ms:0.,ticks:0,target:1,unit_cpu_ms:None,best_target:1,warming_up:true,observations:Vec::new(),retry_after:0,started:std::time::Instant::now()}}
    fn begin_advance(&mut self) {
        self.ticks = 0;
        self.gpu_ms = 0.;
        self.started = std::time::Instant::now();
        self.warming_up = true;
    }
    fn tick(&mut self) -> bool {
        self.ticks+=1;
        let Some(cost)=self.tick_ms.filter(|v|v.is_finite() && *v>0.) else {return true};
        // charge() has added this tick's dispatches to gpu_ms.
        self.ticks>=self.target || self.gpu_ms+cost>constants::SAMPLE_GROUP_GPU_MS
            || self.started.elapsed().as_secs_f64()*1000.>=constants::SIMULATION_RECORD_MS
    }
    fn finished(&mut self) {
        self.measured(self.started.elapsed().as_secs_f64()*1000.);
    }
    /// Account for the next dispatch of a tick; true when the work recorded
    /// so far must be submitted first so that no submission exceeds
    /// SAMPLE_GROUP_GPU_MS. Without a measured cost every dispatch after a
    /// tick's first is submitted on its own.
    fn charge(&mut self, dispatch_ms: Option<f64>, first: bool) -> bool {
        let Some(ms)=dispatch_ms.filter(|v|v.is_finite() && *v>=0.) else {return !first};
        let cut=self.gpu_ms>0. && self.gpu_ms+ms>constants::SAMPLE_GROUP_GPU_MS;
        if cut {self.gpu_ms=0.;}
        self.gpu_ms+=ms;
        cut
    }
    fn measured(&mut self, elapsed_ms: f64) {
        let unit=elapsed_ms/f64::from(self.ticks);
        if self.warming_up {
            // The first cut also retires the view's upload/setup prologue.
            self.warming_up=false;
        } else if elapsed_ms>constants::SIMULATION_RECORD_MS {
            self.target=(f64::from(self.ticks)*constants::SIMULATION_RECORD_MS/elapsed_ms).floor().max(1.) as u32;
            self.observations.clear();
        } else {
            if self.ticks!=self.target {
                // GPU/host scheduling may cut a trial before its target.
                self.target=self.ticks;self.observations.clear();
            }
            self.observations.push(unit);
            if self.observations.len()==constants::SIMULATION_GROUP_OBSERVATIONS {
                self.observations.sort_by(f64::total_cmp);
                let unit=self.observations[self.observations.len()/2];
                self.observations.clear();
                if self.target==self.best_target || self.unit_cpu_ms.is_none_or(|best|unit<best) {
                    // Refresh the baseline rather than comparing forever against
                    // the luckiest observation from an earlier workload.
                    self.unit_cpu_ms=Some(unit);self.best_target=self.target;
                    if self.retry_after==0 {self.target=self.best_target.saturating_add(1);}
                    else {self.retry_after-=1;}
                } else {
                    self.target=self.best_target;
                    self.retry_after=constants::SIMULATION_GROUP_RETRY;
                }
            }
        }
        self.ticks=0;self.gpu_ms=0.;self.started=std::time::Instant::now();
    }

}

/// Convert a render request to a canonical tick, never rounding to output frames.
fn simulation_tick(sim:&v2::Simulation,time:impl Into<vork_time::Request>)->Result<u32> {
    let time=time.into().exact()?;
    let dt=sim.dt.exact();
    ensure!(dt>vork_time::exact::Rational::from_integer(0.into()),"simulation dt must be positive");
    let tick=time.sub(&vork_time::exact::Germ::point(sim.t0.exact())).scale(&dt.recip()).floor();
    if tick<0.into() {return Ok(0)}
    let tick:u32=tick.try_into().context("simulation time exceeds tick capacity")?;
    ensure!(tick<u32::MAX,"simulation time exceeds tick capacity");
    Ok(tick)
}

struct FrameRange {
    page: usize,
    offset: u64,
    bytes: u64,
    installed: Option<wgpu::Buffer>,
    before_pose: Option<wgpu::Buffer>,
}

struct AttributeColumn {
    source: String,
    count: Option<String>,
    page: usize,
    count_page: usize,
    mapping: wgpu::Buffer,
    parameters: wgpu::Buffer,
    groups: u32,
    #[cfg(test)]
    rows: Vec<[u32; 3]>,
    #[cfg(test)]
    width: u32,
}

struct Instance {
    node: usize,
    draw: usize,
    trs: [Option<AttributeBinding>; 3],
    ids: Option<AttributeBinding>,
    capacity: u32,
    count: Option<AttributeBinding>,
    indices: Vec<u32>,
}
pub(crate) struct Slot {
    pub(crate) parents: wgpu::Buffer,
    pub(crate) errors: wgpu::Buffer,
    pub(crate) error_readback: wgpu::Buffer,
    map: Option<(wgpu::ComputePipeline,wgpu::BindGroup)>,
    pipeline: wgpu::ComputePipeline,
    binds: Vec<wgpu::BindGroup>,
    groups: u32,
    width: u32,
    objects: Vec<std::ops::Range<u32>>,
}
impl Compute {
    pub(crate) fn has_trace_snapshot(&self) -> bool { self.trace.is_some() }

    #[cfg(test)]
    pub(crate) fn test_install(r:&Renderer,source:&v2::Scene,base:&std::path::Path,attributes:Option<&ProgramBuffers>,sources:&[Option<&v2::Node>],roots:&[install::MeshRoot],draws:&[install::Draw],rate:vork_time::Time,duration:impl Into<vork_time::Clock>)->Result<Option<Self>> {
        let prepared=prepare(r,source,base,attributes,sources)?;
        Self::install(r,source,base,attributes,&prepared,None,sources,roots,draws,rate,duration,None,None,None,&[],&Default::default())
    }
    pub(crate) fn install(
        r: &Renderer,
        source: &v2::Scene,
        base: &std::path::Path,
        attributes: Option<&ProgramBuffers>,
        prepared: &Prepared,
        query_scene: Option<crate::compute_trace::Scene<'_>>,
        sources: &[Option<&v2::Node>],
        roots: &[install::MeshRoot],
        draws: &[install::Draw],
        rate: vork_time::Time,
        duration: impl Into<vork_time::Clock>,
        geometry_inputs: Option<crate::geometry_sampling::Inputs>,
        takes: Option<crate::take_playback::Takes>,
        mut sample: Option<&mut InputSampler<'_>>,
        material_buffers: &[(String, u32)],
        opened: &crate::footage::Opened,
    ) -> Result<Option<Self>> {
        if !source.programs.values().any(|p| p.is_compute()) && !draws.iter().any(|draw|draw.computed) && !source.geometry.values().any(|g|g.take.is_some()) {
            return Ok(None);
        }
        let fps=rate.as_f32();
        let attributes = attributes.context("compute requires named buffers")?;
        let mut pages = attributes.storage.clone();
        let global_programs = global_solver_consumers(source, sources);
        let positions = source.geometry.values()
            .filter(|g| matches!(g.topology, v2::Topology::Triangles | v2::Topology::Curves))
            .filter_map(|g| g.attributes.get("POSITION").cloned()).collect();
        let position_programs = sampled_position_programs(source, positions);
        let recorded = source.take_destinations();
        let mut geometry_scopes = Vec::new();
        let mut copy = r.device.create_command_encoder(&Default::default());
        for draw in draws.iter().filter(|draw| draw.computed) {
            let root = &roots[draw.object as usize];
            if let Some(scope) = geometry_scopes.iter_mut().find(|scope: &&mut GeometryScope|
                scope.node == root.node && scope.instance == root.instance_index) {
                scope.objects.insert(draw.object);
                continue;
            }
            let Some(v2::Node { kind: v2::NodeKind::Mesh { geometry, .. }, .. }) = sources[root.node] else { continue; };
            let geometry_name = geometry.clone();
            let geometry = &source.geometry[&geometry_name];
            let names: BTreeSet<String> = geometry.attributes.values().chain(geometry.widths.iter()).chain(geometry.count.iter()).chain(geometry.ids.iter()).chain(geometry.status.iter().map(|s| &s.buffer)).cloned().collect();
            let (programs, state) = geometry_solver_dependencies(source, names.clone());
            if !programs.is_empty() && programs.is_subset(&global_programs) {
                // Keep the geometry view, but alias its geometry-independent named
                // state and schedule the connected programs only once globally.
                geometry_scopes.push(GeometryScope {objects:BTreeSet::from([draw.object]),node:root.node,
                    instance:root.instance_index,geometry:geometry_name,programs:BTreeSet::new(),outputs:names,
                    buffers:ProgramBuffers {storage:attributes.storage.clone(),bindings:attributes.bindings.clone(),initial_identity:attributes.initial_identity.clone()},
                    pages:(0..attributes.storage.len()).collect()});
                continue;
            }
            let (buffers, scope_pages) = private_geometry_buffers(r, attributes, &state, &names, recorded, &mut pages, &mut copy)?;
            geometry_scopes.push(GeometryScope { objects: BTreeSet::from([draw.object]), node: root.node,
                instance: root.instance_index, geometry: geometry_name, programs, outputs:names, buffers, pages: scope_pages });
        }
        if !geometry_scopes.is_empty() { crate::command_finish::Segments::submit(&r.queue, copy); }
        let mut initial = Vec::new();
        let mut previous = Vec::new();
        let mut encoder = r.device.create_command_encoder(&Default::default());
        for (index, page) in pages.iter().enumerate() {
            let buffer = crate::gpu_memory::buffer(
                &r.device,
                &wgpu::BufferDescriptor {
                    label: Some("compute initial page"),
                    size: page.size(),
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                },
            );
            encoder.copy_buffer_to_buffer(page, 0, &buffer, 0, page.size());
            initial.push(buffer);
            if index < attributes.storage.len() { previous.push(crate::gpu_memory::buffer(
                &r.device,
                &wgpu::BufferDescriptor {
                    label: Some("requested previous placement pose"),
                    size: page.size(),
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST
                        | if cfg!(test) { wgpu::BufferUsages::COPY_SRC } else { wgpu::BufferUsages::empty() },
                    mapped_at_creation: false,
                },
            )); }
        }
        let mut previous_state = PreviousState::default();
        let mut dispatches = Vec::new();
        let mut identity = blake3::Hasher::new();
        identity.update(&serde_json::to_vec(&source.simulation)?);
        let materials: std::collections::BTreeMap<_, _> = source.materials.iter()
            .filter(|(_, material)| source.programs.get(&material.program)
                .is_some_and(|p| p.schedule == Some(ComputeSchedule::Simulation))).collect();
        identity.update(&serde_json::to_vec(&materials)?);
        if let Some(sim) = &source.simulation {
            // Use decoded initial bytes, not reopened files or unrelated render inputs.
            for name in &sim.state {
                identity.update(name.as_bytes());
                identity.update(attributes.initial_identity[name].as_bytes());
            }
        }

        let tick = init(
            &r.device,
            "compute tick",
            &[0; 16],
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let mut placement_sources = BTreeSet::new();
        // Named frame consumers bind instance columns, dense grids, and
        // implicit status. Object-local gathers add their own mesh outputs.
        let mut frame_readers: BTreeSet<_> = source.buffers.iter().filter(|(_, buffer)| buffer.dims.is_some())
            .map(|(name, _)| name.clone()).collect();
        frame_readers.extend(source.geometry.values().filter(|g| matches!(g.topology, v2::Topology::Implicit))
            .filter_map(|g| g.status.as_ref().map(|status| status.buffer.clone())));
        // Reuse the installed draw sources; no second scene-tree walk or capacity registry.
        for node in sources.iter().flatten() {
            if let v2::NodeKind::Mesh { instances: Some(inst), .. } = &node.kind {
                for key in ["TRANSLATION", "ROTATION", "SCALE"] {
                    if let Some(name) = inst.attributes.get(key) { placement_sources.insert(name.clone()); }
                }
                placement_sources.extend(inst.count.iter().chain(inst.ids.iter()).cloned());
                frame_readers.extend(inst.attributes.values().chain(inst.count.iter()).chain(inst.ids.iter()).cloned());
            }
        }
        let filters:Vec<_>=prepared.values().flat_map(|p|p.artifact.queries.iter().copied()).collect();
        let trace=if filters.is_empty() {None} else {Some(crate::compute_trace::Queries::new(r,&filters,source,query_scene.context("compute trace requires an installed geometry snapshot")?,roots,draws)?)};
        if let Some(trace)=&trace {identity.update(trace.identity.as_bytes());}
        // Global named readers retain their original namespace. Geometry
        // consumers bind only their object's dependency slice.
        let mut programs = Vec::new();
        for (name, material, program) in source.compute_materials() {
            if global_programs.contains(name) || !geometry_scopes.iter().any(|scope| scope.programs.contains(name)) {
                programs.push((name, material, program, attributes, None));
            }
            programs.extend(geometry_scopes.iter().enumerate().filter(|(_, scope)| scope.programs.contains(name))
                .map(|(index, scope)| (name, material, program, &scope.buffers, Some(index))));
        }
        programs.sort_by_key(|(_, material, _, _, _)| &material.program);
        for (name, material, program, attributes, scope_index) in programs {
            let threads = program
                .dispatch
                .context("compute dispatch required")?
                .threads();
            let groups = [
                threads[0].div_ceil(constants::PROGRAM_WORKGROUP),
                threads[1],
                threads[2],
            ];
            let tiles = dispatch_tiles(
                groups,
                r.device.limits().max_compute_workgroups_per_dimension,
            );
            let scope = scope_index.map(|index| &geometry_scopes[index]);
            let prepared=prepared.get(&(name.clone(),scope.map(|scope|scope.geometry.clone())))
                .with_context(||format!("compute {name}: missing prepared geometry context"))?;
            let artifact=&prepared.artifact;
            let used=&prepared.used;
            let key=prepared.key;
            let implicit=&prepared.implicit;
            let input_binding=prepared.input_binding;
            if program.schedule == Some(ComputeSchedule::Simulation) {
                identity.update(key.as_bytes());
                identity.update(bytemuck::cast_slice(&threads));
                identity.update(bytemuck::cast_slice(&prepared.layout));
                identity.update(&serde_json::to_vec(&material.buffer_inputs().collect::<Vec<_>>())?);
                // Bind retained simulation to the compiled code and reflected
                // defaults, never to dependency bytes reopened after compilation.
                identity.update(&serde_json::to_vec(artifact)?);
            }
            if !artifact.warnings.trim().is_empty() {
                crate::warnings::diagnostic(&vork_slang::compute_diagnostic(artifact.warnings.trim(), &prepared.origin));
            }
            let layout_usage=if prepared.uniform_layout {wgpu::BufferUsages::UNIFORM} else {wgpu::BufferUsages::STORAGE};
            let layout_buffer=init(&r.device,"compute binding layout",bytemuck::cast_slice(&prepared.layout),layout_usage);
            let mut types = vec![(0, None), (1, None), (2,(!prepared.uniform_layout).then_some(true))];
            types.extend(used.iter().enumerate().map(|(index, page)|
                (index as u32 + 4, Some(!prepared.writable_pages.contains(page)))));
            let mut shader = artifact.wgsl.clone();
            let has_inputs = !artifact.inputs.fields.is_empty();
            if has_inputs {
                let binding = input_binding;
                types.push((binding, Some(true)));
                writeln!(
                    shader,
                    "@group(0) @binding({binding}) var<storage,read> vork_compute_inputs:array<u32>; fn vork_material_word(i:u32)->u32{{return vork_compute_inputs[i];}}"
                )?;
            }
            let active = used_compute_bindings(&shader)?;
            let mut implicit_buffers = Vec::new();
            for binding in implicit.iter().filter(|binding| active.contains(&binding.binding)) {
                let buffer = match binding.input {
                    GeometryInput::Predecessor(page) => scope.and_then(|scope| scope.objects.first())
                        .and_then(|object| geometry_inputs.as_ref().and_then(|inputs| inputs.page(*object,page)))
                        .unwrap_or(&initial[page as usize]).clone(),
                    GeometryInput::Reference => geometry_inputs.as_ref().and_then(|inputs|inputs.reference.as_ref()).context("geometry reference table was not installed")?.buffer.clone(),
                    GeometryInput::Previous(local_page) => {
                        let page = scope.map_or(local_page as usize, |scope| scope.pages[local_page as usize]);
                        let snapshot = previous_state.bind(r, &pages, page).clone();
                        let schedule = program.schedule.context("compute schedule required")?;
                        for (column,name) in material.buffer_inputs().map(|(_, name)| name).enumerate() {
                            if !artifact.previous_columns.contains(&(column as u32)) { continue; }
                            let layout = &attributes.bindings[name];
                            for span in layout.spans.iter().filter(|span| span.page == local_page) {
                                let range = (schedule, page, u64::from(span.offset)*4, u64::from(span.count)*u64::from(layout.width)*4);
                                if !previous_state.ranges.contains(&range) { previous_state.ranges.push(range); }
                            }
                        }
                        snapshot
                    }
                };
                types.push((binding.binding, Some(true)));
                implicit_buffers.push((binding.binding, buffer));
            }
            let storage_limit=crate::pipelines::scalar_storage_limit(&r.device.limits(),r.adapter_info.backend==wgpu::Backend::Metal,2+u32::from(prepared.uniform_layout));
            ensure!(types.iter().filter(|(_, ty)| ty.is_some()).count() as u32 <= storage_limit,
                crate::gpu_memory::device_limit(format_args!("compute {name}: geometry/previous-state inputs and buffer pages"), format_args!("{} storage bindings",types.iter().filter(|(_,ty)|ty.is_some()).count()), format_args!("{} storage bindings",storage_limit), "reduce compute buffer pool sizes or the number of input buffers"));
            let query_program=!artifact.queries.is_empty();
            let group=if query_program {1} else {0};
            let pipeline=if query_program {trace.as_ref().unwrap().pipeline(r,prepared,&types)?}
                else {pipeline_layout_explicit(r,&shader,name,&types,"vork_entry")};
            {
                let values = material.inputs.iter().filter(|(_, value)| !matches!(value, v2::Input::Buffer(_)))
                    .map(|(key, value)| Ok((key.clone(), serde_json::to_value(value)?)))
                    .collect::<Result<std::collections::BTreeMap<_, _>>>()?;
                let mut words = artifact.inputs.pack(&values, |name,value| {
                    ensure!(artifact.inputs.fields.iter().any(|field|field.name==name && field.ty==vork_slang::Type::Geometry),"compute input {name}: use a numeric input or a Geometry handle");
                    let target=value.get("geometry").and_then(serde_json::Value::as_str).with_context(||format!("compute input {name}: Geometry requires {{geometry: mesh-node-name}}"))?;
                    crate::geometry_reference::handle(source,target)
                })?;
                let animation = programs::InputAnimation::new_in(source, base, name, &artifact.inputs, &mut words, opened)?;
                if program.schedule == Some(ComputeSchedule::Simulation) {
                    if let Some(animation) = &animation { identity.update(animation.identity().as_bytes()); }
                }
                let input = has_inputs.then(|| {
                    init(
                        &r.device,
                        "compute inputs",
                        bytemuck::cast_slice(&words),
                        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    )
                });
                let mut bindings = Vec::new();
                for &(groups, mut offset) in &tiles {
                    // Y and Z dispatch exactly. Only X rounds up to the workgroup size.
                    offset[3] = threads[0] - offset[0];
                    let offset = init(
                        &r.device,
                        "compute dispatch offset",
                        bytemuck::cast_slice(&offset),
                        wgpu::BufferUsages::UNIFORM,
                    );
                    let mut entries = vec![
                        entry(0, tick.as_entire_binding()),
                        entry(1, offset.as_entire_binding()),
                        entry(2, layout_buffer.as_entire_binding()),
                    ];
                    for (i, page) in used.iter().enumerate() {
                        entries.push(entry(
                            i as u32 + 4,
                            attributes.storage[*page as usize].as_entire_binding(),
                        ));
                    }
                    if has_inputs {
                        entries.push(entry(
                            input_binding,
                            input.as_ref().unwrap().as_entire_binding(),
                        ));
                    }
                    for (binding, buffer) in &implicit_buffers { entries.push(entry(*binding, buffer.as_entire_binding())); }
                    let bind = r.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some(name),
                        layout: &pipeline.get_bind_group_layout(group),
                        entries: &entries,
                    });
                    bindings.push((bind, groups));
                }
                let writes: Vec<_> = material.buffer_inputs().map(|(_, b)| b)
                    .filter(|name| source.compute_binding_writable(program, name)).cloned().collect();
                dispatches.push(Dispatch {
                    samples_position: position_programs.contains(name),
                    queries:query_program,
                    name: material.program.clone(),
                    writes_placement: writes.iter().any(|name| placement_sources.contains(name)),
                    writes,
                    pipeline: pipeline.clone(),
                    tiles: bindings,
                    schedule: program.schedule.context("compute schedule required")?,
                    inputs: input.map(|input| (input, words, animation)),
                });
            }
        }
        let mut instances = Vec::new();
        for (i, draw) in draws.iter().enumerate() {
            let root = &roots[draw.object as usize];
            if let Some(node @ ::vork_scene::v2::Node {
                kind:
                    ::vork_scene::v2::NodeKind::Mesh {
                        instances: Some(inst),
                        ..
                    },
                ..
            }) = sources[root.node]
            {
                if places_instances(source, node) {
                    let binding = |column: Option<&String>| -> Result<Option<AttributeBinding>> {
                        column.map(|name| attributes.bindings.get(name).cloned()
                            .context("compute instance column must be a retained binding")).transpose()
                    };
                    let trs = [binding(inst.attributes.get("TRANSLATION"))?,binding(inst.attributes.get("ROTATION"))?,binding(inst.attributes.get("SCALE"))?];
                    let capacity = inst.ids.iter().chain(inst.attributes.values()).next().and_then(|name| attributes.bindings.get(name))
                        .context("instance columns require a retained binding")?.count;
                    let count = inst
                        .count
                        .as_ref()
                        .map(|b| {
                            attributes
                                .bindings
                                .get(b)
                                .cloned()
                                .context("instance count must be a compute binding")
                        })
                        .transpose()?;
                    ensure!(
                        count.as_ref().is_none_or(|b| b.count == 1 && b.width == 1),
                        "instance count requires exactly one u32"
                    );
                    instances.push(Instance {
                        node: root.node,
                        draw: i,
                        trs,
                        ids: binding(inst.ids.as_ref())?,
                        capacity,
                        count,
                        indices: draw
                            .instances
                            .clone()
                            .map(|object| {
                                roots[object as usize]
                                    .instance_index
                                    .expect("compute instance index")
                            })
                            .collect(),
                    });
                }
            }
        }
        // Only TRS and membership participate in the object bridge. In
        // particular a cloth/particle solver's unrelated dense scratch must
        // not be copied for every shutter sample's historical placement.
        let mut placement_ranges: Vec<_> = instances.iter()
            .flat_map(|instance| instance.trs.iter().flatten().chain(instance.count.iter()).chain(instance.ids.iter()))
            .flat_map(|binding| binding.spans.iter().map(move |span|
                (span.page as usize, u64::from(span.offset)*4,
                 u64::from(span.count)*u64::from(binding.width)*4)))
            .collect();
        placement_ranges.sort_unstable();
        placement_ranges.dedup();
        let count=if dispatches.iter().any(|d|d.schedule==ComputeSchedule::Frame) {
            (duration.into().exact()*vork_time::exact::decimal(&rate.to_string())?).ceil().to_integer()
        }else{1.into()};
        let frames:u32=count.try_into().context("compute frame grid exceeds u32 capacity")?;
        ensure!(frames>0,"compute frame grid must be nonempty");
        // Geometry adds immutable retained columns to these pages. Only producer-
        // owned ranges reset and publish on seeks; sharing a page is not a write.
        let frame_sources: Vec<String> = dispatches.iter()
            .filter(|d| d.schedule == ComputeSchedule::Frame)
            .flat_map(|d| d.writes.iter().cloned()).collect::<BTreeSet<_>>().into_iter().collect();
        let posed_sources: BTreeSet<_> = dispatches.iter()
            .filter(|d| d.samples_position && d.schedule == ComputeSchedule::Frame)
            .flat_map(|d| &d.writes).collect();
        let mut simulation_ranges = Vec::new();
        let mut exposure_ranges = std::collections::BTreeMap::<_, (bool, bool)>::new();
        let install_sources: BTreeSet<_> = dispatches.iter().filter(|d| d.schedule == ComputeSchedule::Install)
            .flat_map(|d| &d.writes).collect();
        let mut frame_ranges = std::collections::BTreeMap::<_, (bool, bool)>::new();
        // A surface copies from the unique private producer when there is one.
        // Resolve ownership once. The copy and its exposure reader are built from
        // the same physical span, for both intermediate state and mesh outputs.
        let surface_bindings: std::collections::BTreeMap<_, _> = material_buffers.iter().map(|(name, address)| {
            let mut owners = geometry_scopes.iter().enumerate().filter(|(_, scope)|
                !scope.programs.is_empty() && scope.buffers.bindings.contains_key(name));
            let owner = owners.next().filter(|_| owners.next().is_none()).map(|(index, _)| index);
            (name.as_str(), (owner, *address))
        }).collect();
        let mut material_buffer_copies = Vec::new();
        for (scope_index, attributes, scope) in std::iter::once((None, attributes, None))
            .chain(geometry_scopes.iter().enumerate().map(|(index, scope)| (Some(index), &scope.buffers, Some(scope)))) {
            for (name, binding) in &attributes.bindings {
                let material = surface_bindings.get(name.as_str()).filter(|(owner, _)| *owner == scope_index);
                let simulated = source.simulation.as_ref().is_some_and(|s| s.state.contains(name));
                let recorded = recorded.contains(name);
                let varies = recorded || simulated || frame_sources.contains(name);
                if !varies && material.is_none() { continue; }
                for span in &binding.spans {
                    let page = scope.map_or(span.page as usize, |scope| scope.pages[span.page as usize]);
                    let range = (page, u64::from(span.offset) * 4, u64::from(span.count) * u64::from(binding.width) * 4);
                    if let Some((_, address)) = material {
                        material_buffer_copies.push(install::MaterialBufferCopy {
                            name: name.clone(), source: pages[page].clone(), source_bytes: range.1,
                            destination_bytes: 4 * (u64::from(*address) + u64::from(span.first) * u64::from(binding.width)),
                            size_bytes: range.2,
                        });
                    }
                    if !varies { continue; }
                    let geometry = scope.is_some_and(|scope| scope.outputs.contains(name));
                    let frame = material.is_some() || (frame_readers.contains(name) && (scope.is_none() || geometry));
                    if geometry || frame {
                        let readers = exposure_ranges.entry(range).or_default();
                        readers.0 |= geometry;
                        readers.1 |= frame;
                    }
                    // Recorded columns select their own samples on replay. Only
                    // solver-owned ranges are reset from seeds and checkpoints.
                    if recorded { continue; }
                    if simulated {
                        simulation_ranges.push(range);
                    } else {
                        let flags = frame_ranges.entry(range).or_default();
                        flags.0 |= install_sources.contains(name);
                        flags.1 |= posed_sources.contains(name);
                    }
                }
            }
        }
        simulation_ranges.sort_unstable();
        simulation_ranges.dedup();
        // Only overlapping install and frame outputs need a replay seed. Each
        // seed fits the same binding limit as the source span it snapshots.
        let frame_ranges = frame_ranges.into_iter().map(|((page, offset, bytes), (written_at_install, sampled))| {
            let installed = written_at_install.then(|| crate::gpu_memory::buffer(&r.device, &wgpu::BufferDescriptor {
                label: Some("installed frame replay seed"), size: bytes,
                usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            }));
            let before_pose = sampled.then(|| crate::gpu_memory::buffer(&r.device, &wgpu::BufferDescriptor {
                label: Some("geometry frame input state"), size: bytes,
                usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            }));
            FrameRange { page, offset, bytes, installed, before_pose }
        }).collect();
        // Static placement columns already have their correct values in the
        // working pages, even when the requested previous key differs.
        let exposure_placement_ranges = placement_ranges.iter()
            .filter(|range| exposure_ranges.contains_key(range)).copied().collect();
        let mut exposure_pages: Vec<ExposurePage> = Vec::new();
        for ((page, offset, size), (geometry, frame)) in exposure_ranges {
            if exposure_pages.last().is_none_or(|p| p.page != page) {
                exposure_pages.push(ExposurePage { page, bytes: 0, ranges: Vec::new() });
            }
            let packed = exposure_pages.last_mut().unwrap();
            packed.ranges.push(ExposureRange { offset, packed: packed.bytes, size, geometry, frame });
            packed.bytes += size;
        }
        let result = Self {
            takes,
            geometry_inputs,
            trace,
            dispatches,
            geometry_scopes,
            material_buffer_copies,
            previous_state,
            named_pages: attributes.storage.len(),
            pages,
            initial,
            previous,
            placement_ranges,
            device: r.device.clone(),
            timestamp_period: r.queue.get_timestamp_period(),
            simulation: source.simulation.clone(),
            simulation_ranges,
            frame_ranges,
            frame_sources,
            exposure_ranges: exposure_pages,
            exposure_placement_ranges,
            frame_reads_simulation: source.frame_reads_simulation(),
            checkpoint_store: r.disk_cache.clone(),
            gpu_only_checkpoints: geometry_checkpoints(source),
            identity: identity.finalize(),
            tick,
            fps,
            rate,
            frames,
            cursor: Mutex::new(Cursor::default()),
            instances,
            material_attributes: Vec::new(),
            attribute_pipeline: None,
            bridge: None,
        };
        // Install dispatches run now; seeks replay them from the same initial bytes.
        let mut cursor = result.cursor.lock().expect("compute cursor poisoned");
        if result.dispatches.iter().any(|dispatch| dispatch.schedule == ComputeSchedule::Install) {
            result.sample_inputs(&mut encoder, &mut cursor, &vork_time::Request::Frame(0, result.rate))?;
            if let Some(sample) = sample.as_mut() {
                sample(&mut encoder, ComputeSchedule::Install, &vork_time::Request::Frame(0, result.rate))?;
            }
        }
        // Installation has no measured dispatch cost: submit each install and
        // initialization dispatch on its own, so no submission holds the GPU
        // for more than one dispatch (a Water init is 189 of them).
        let mut cut = |encoder: &mut wgpu::CommandEncoder, ordinal: usize| if ordinal > 0 {
            let next = r.device.create_command_encoder(&Default::default());
            crate::command_finish::Segments::submit(&r.queue, std::mem::replace(encoder, next));
        };
        result.run_at(&mut encoder, &mut cursor, ComputeSchedule::Install, 0., false, &mut cut);
        for range in &result.frame_ranges {
            if let Some(seed) = &range.installed {
                encoder.copy_buffer_to_buffer(&result.pages[range.page], range.offset, seed, 0, range.bytes);
            }
        }
        if let Some(sim) = &result.simulation {
            result.sample_inputs(&mut encoder, &mut cursor, &vork_time::Request::Tick(0, sim.t0.clone(), sim.dt.clone()))?;
            if let Some(sample) = sample.as_mut() {
                sample(&mut encoder, ComputeSchedule::Install, &vork_time::Request::Tick(0, sim.t0.clone(), sim.dt.clone()))?;
            }
            result.set_tick(&mut encoder, 0, sim.t0.as_f64(), 0., sim.seed);
            result.run_named(&mut encoder, &mut cursor, &sim.init, sim.t0.as_f64() as f32, &mut cut);
        }
        crate::command_finish::Segments::submit(&r.queue, encoder);
        drop(cursor);
        Ok(Some(result))
    }
    pub(crate) fn geometry_buffers(&self, object: u32) -> Option<&ProgramBuffers> {
        self.geometry_scopes.iter().find(|scope| scope.objects.contains(&object)).map(|scope| &scope.buffers)
    }
    pub(crate) fn varying(&self, sources: &BTreeSet<String>) -> bool {
        self.takes.as_ref().is_some_and(|takes| takes.varies(sources)) || self.dispatches.iter().any(|d|d.schedule != ComputeSchedule::Install && d.writes.iter().any(|n|sources.contains(n)))
    }
    pub(crate) fn geometry_uses_simulation_clock(&self, sources: &[String]) -> bool {
        self.simulation.is_some() && !self.dispatches.iter().any(|d|d.schedule==ComputeSchedule::Frame && d.writes.iter().any(|n|sources.contains(n)))
    }
    pub(crate) fn geometry_time_key(&self,sources:&[String],time:impl Into<vork_time::Request>)->Result<ComputeTimeKey> {
        self.time_key(&time.into(), |d| d.writes.iter().any(|n| sources.contains(n)))
    }
    pub(crate) fn request_key(&self,time:&vork_time::Request)->Result<ComputeTimeKey> {
        self.time_key(time, |_| true)
    }
    fn time_key(&self, time: &vork_time::Request, relevant: impl Fn(&Dispatch) -> bool) -> Result<ComputeTimeKey> {
        let mut key = ComputeTimeKey::nominal(0, 0);
        if let Some(sim) = &self.simulation {
            if self.dispatches.iter().any(|d| d.schedule == ComputeSchedule::Simulation && relevant(d)) {
                key.tick = simulation_tick(sim, time)?;
            }
        }
        let mut frames = self.dispatches.iter().filter(|d| d.schedule == ComputeSchedule::Frame && relevant(d)).peekable();
        if frames.peek().is_some() {
            key.frame = nominal_frame(time, self.rate, self.frames)?;
            if frames.any(|d| d.samples_position) { time.exact()?.append_key(&mut key.pose); }
        }
        if let Some(takes)=&self.takes {takes.append_key(time,&mut key.pose)?;}
        Ok(key)
    }
    pub(crate) fn validate_request(&self,time:&vork_time::Request)->Result<()> {
        time.numeric()?;
        if let Some(sim)=&self.simulation {
            let tick=simulation_tick(sim,time)?;
            vork_time::Request::Tick(tick,sim.t0.clone(),sim.dt.clone()).numeric()?;
        }
        Ok(())
    }
    pub(crate) fn bind_material_attributes(&mut self, r: &Renderer, buffers: &ProgramBuffers,
        rows: Vec<(String, Option<String>, u32, u32)>) -> Result<()> {
        if rows.is_empty() { return Ok(()); }
        let mut columns = std::collections::BTreeMap::new();
        for (source, count, index, destination) in rows {
            let mut owners = self.geometry_scopes.iter().filter(|scope| scope.outputs.contains(&source));
            let owner = owners.next().filter(|_| owners.next().is_none());
            let binding = &owner.map_or(buffers, |scope| &scope.buffers).bindings[&source];
            let span = binding.spans.iter().find(|span| index >= span.first && index - span.first < span.count)
                .context("material attribute row has no installed range")?;
            let page = owner.map_or(span.page as usize, |scope| scope.pages[span.page as usize]);
            columns.entry((source, count, page, binding.width)).or_insert_with(Vec::new)
                .push([index, span.offset + (index - span.first) * binding.width, destination]);
        }
        self.attribute_pipeline = Some(pipeline_layout(r, include_str!("attribute_publication.wgsl"),
            "publish instance column", &[Some(true), Some(true), Some(true), Some(false), None], "publish"));
        for ((source, count, page, width), mut rows) in columns {
            rows.sort_unstable();
            let live = count.as_ref().map(|name| &buffers.bindings[name].spans[0]);
            let count_page = live.map_or(page, |s| s.page as usize);
            let groups = u32::try_from(rows.len())?.div_ceil(64).min(256);
            let params = [width, live.map_or(u32::MAX, |s| s.offset), groups * 64, rows.len() as u32];
            self.material_attributes.push(AttributeColumn { source, count, page, count_page, groups,
                mapping: init(&r.device, "attribute destinations", bytemuck::cast_slice(&rows), wgpu::BufferUsages::STORAGE),
                parameters: init(&r.device, "attribute column extent", bytemuck::cast_slice(&params), wgpu::BufferUsages::UNIFORM),
                #[cfg(test)] rows, #[cfg(test)] width,
            });
        }
        Ok(())
    }
    pub(crate) fn has_material_attributes(&self) -> bool { !self.material_attributes.is_empty() }
    pub(crate) fn publish_material_attributes(&self, encoder: &mut wgpu::CommandEncoder,
        cursor: &Cursor, changes: &mut values::ChangeTracker, records: &wgpu::Buffer) {
        let Some(pipeline) = &self.attribute_pipeline else { return };
        for (index, column) in self.material_attributes.iter().enumerate() {
            let revisions = [cursor.publications.get(&column.source).copied().unwrap_or(0),
                column.count.as_ref().and_then(|name| cursor.publications.get(name)).copied().unwrap_or(0)];
            if !changes.changed(values::ChangeKey::MaterialColumn(index), bytemuck::cast_slice(&revisions)) { continue; }
            changes.publish(values::ChangeKey::MaterialAttributes);
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("publish instance column"), layout: &pipeline.get_bind_group_layout(0),
                entries: &[entry(0,self.pages[column.page].as_entire_binding()),
                    entry(1,self.pages[column.count_page].as_entire_binding()), entry(2,column.mapping.as_entire_binding()),
                    entry(3,records.as_entire_binding()), entry(4,column.parameters.as_entire_binding())],
            });
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(column.groups, 1, 1);
        }
    }
    pub(crate) fn publish_queries(&self,r:&Renderer,encoder:&mut wgpu::CommandEncoder,destination:&wgpu::Buffer) {
        if let Some(trace)=&self.trace {trace.publish(r,encoder,destination);}
        if let Some(inputs)=&self.geometry_inputs {inputs.publish_errors(r,encoder,destination);}
    }
    pub(crate) fn has_simulation(&self) -> bool { self.simulation.is_some() }
    pub(crate) fn has_instances(&self) -> bool {
        !self.instances.is_empty()
    }
    pub(crate) fn computed_draw(&self, draw: usize) -> bool {
        self.instances.iter().any(|i| i.draw == draw)
    }
    fn run(&self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor, schedule: ComputeSchedule, frame: u32) {
        self.run_at(encoder, cursor, schedule, frame as f32 / self.fps, false, &mut |_, _| {});
    }
    /// `cut(encoder, k)` runs before the schedule's dispatch k and may submit
    /// the work recorded so far, bounding each submission's GPU time.
    fn run_at(&self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor,
        schedule: ComputeSchedule, time: f32, positions_only: bool, cut: &mut dyn FnMut(&mut wgpu::CommandEncoder, usize)) {
        self.previous_state.capture(encoder, &self.pages, schedule);
        for (ordinal, dispatch) in self.dispatches.iter().filter(|d| d.schedule == schedule && (!positions_only || d.samples_position)).enumerate() {
            cut(encoder, ordinal);
            dispatch.publish(cursor);
            self.inputs(encoder, dispatch, time);
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&dispatch.pipeline);
            if dispatch.queries {self.trace.as_ref().unwrap().bind(&mut pass);}
            for (bind, groups) in &dispatch.tiles {
                #[cfg(test)]
                if schedule == ComputeSchedule::Frame { cursor.frame_dispatches += 1; }
                pass.set_bind_group(if dispatch.queries {1} else {0}, bind, &[]);
                pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
            }
        }
    }
    fn inputs(&self, encoder: &mut wgpu::CommandEncoder, dispatch: &Dispatch, time: f32) {
        if let Some((input, words, Some(animation))) = &dispatch.inputs {
            let mut words = words.clone();
            animation.words(time, &mut words);
            let upload = init(&self.device, "compute sampled inputs", bytemuck::cast_slice(&words), wgpu::BufferUsages::COPY_SRC);
            encoder.copy_buffer_to_buffer(&upload, 0, input, 0, upload.size());
        }
    }
    fn set_tick(&self, encoder: &mut wgpu::CommandEncoder, index: u32, time: f64, dt: f64, seed: u32) {
        let bytes = [index, (time as f32).to_bits(), (dt as f32).to_bits(), seed];
        let upload = init(&self.device, "simulation clock", bytemuck::cast_slice(&bytes), wgpu::BufferUsages::COPY_SRC);
        encoder.copy_buffer_to_buffer(&upload, 0, &self.tick, 0, 16);
    }
    fn named_dispatches(&self, names: &[String]) -> usize {
        names.iter().map(|name|self.dispatches.iter().filter(|d|&d.name==name).count()).sum()
    }
    fn run_named(&self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor, names: &[String], time: f32, cut: &mut dyn FnMut(&mut wgpu::CommandEncoder, usize)) {
        self.run_named_uploaded(encoder,cursor,names,time,None,None,cut);
    }
    /// `cut(encoder, k)` runs before dispatch k, as for run_at. With queries,
    /// timestamp 0 begins dispatch 0 and timestamp k+1 ends dispatch k.
    fn run_named_uploaded(&self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor, names: &[String], time: f32, upload: Option<(&ReplayUpload,u32)>, probe: Option<&TickProbe>, cut: &mut dyn FnMut(&mut wgpu::CommandEncoder, usize)) {
        self.previous_state.capture(encoder, &self.pages, ComputeSchedule::Simulation);
        let limit=probe.map_or(0,|p|p.count as usize-1);
        let mut ordinal=0usize;
        for name in names {
            for (index,dispatch) in self.dispatches.iter().enumerate().filter(|(_,d)| &d.name == name) {
                cut(encoder, ordinal);
                dispatch.publish(cursor);
                if let Some((page,step))=upload.filter(|(p,_)|p.inputs[index].is_some()) {
                    let (offset,bytes)=page.inputs[index].unwrap();
                    let input=&dispatch.inputs.as_ref().unwrap().0;
                    encoder.copy_buffer_to_buffer(&page.buffer,page.offset(step)+offset,input,0,bytes);
                } else {self.inputs(encoder, dispatch, time);}
                // Separate compute passes supply the storage-write -> read/write barrier.
                let timestamp_writes=probe.filter(|_|ordinal<limit).map(|probe|wgpu::ComputePassTimestampWrites {
                    query_set:&probe.queries,beginning_of_pass_write_index:(ordinal==0).then_some(0),end_of_pass_write_index:Some(ordinal as u32+1),
                });
                ordinal+=1;
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {label:None,timestamp_writes});
                pass.set_pipeline(&dispatch.pipeline);
            if dispatch.queries {self.trace.as_ref().unwrap().bind(&mut pass);}
                for (bind, groups) in &dispatch.tiles {
                    pass.set_bind_group(if dispatch.queries {1} else {0}, bind, &[]);
                    pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
                }
            }
        }
    }
    fn replay_upload(&self, sim: &v2::Simulation, first: u32, target: u32, page_bytes: u64) -> ReplayUpload {
        let limit=page_bytes.min(self.device.limits().max_buffer_size).max(16);
        let mut words_per_tick=4usize;
        let mut inputs=vec![None;self.dispatches.len()];
        for (index,dispatch) in self.dispatches.iter().enumerate().filter(|(_,d)|sim.steps.contains(&d.name)) {
            if let Some((_,words,Some(_)))=&dispatch.inputs {
                inputs[index]=Some((words_per_tick as u64*4,words.len() as u64*4));
                words_per_tick+=words.len();
            }
        }
        // A single tick may contain more numeric inputs than one upload page.
        // Keep that valid scene on its ordinary per-dispatch input upload path.
        if words_per_tick as u64*4>limit {words_per_tick=4;inputs.fill(None);}
        let stride=words_per_tick as u64*4;
        let count=u64::from(target-first).min(limit/stride) as u32;
        let end=first+count;
        let mut data=Vec::with_capacity(count as usize*words_per_tick);
        for step in first..end {
            let time=sim.t0.as_f64()+f64::from(step)*sim.dt.as_f64();
            data.extend_from_slice(&[step,(time as f32).to_bits(),(sim.dt.as_f64() as f32).to_bits(),sim.seed]);
            for (index,dispatch) in self.dispatches.iter().enumerate() {
                if inputs[index].is_none() {continue;}
                let (_,words,Some(animation))=dispatch.inputs.as_ref().unwrap() else {unreachable!()};
                let start=data.len();data.extend_from_slice(words);
                animation.words(time as f32,&mut data[start..]);
            }
        }
        ReplayUpload {buffer:init(&self.device,"simulation replay clocks and inputs",bytemuck::cast_slice(&data),wgpu::BufferUsages::COPY_SRC),first,end,stride,inputs}
    }
    fn checkpoint_path(&self, tick: u32) -> PathBuf {
        let mut key = blake3::Hasher::new();
        key.update(self.identity.as_bytes());
        key.update(&tick.to_le_bytes());
        self.checkpoint_store.path("simulation", 1, key.finalize())
    }
    fn checkpoint_size(&self) -> u64 {
        self.simulation_ranges.iter().map(|r| r.2).sum()
    }
    fn restore_checkpoint(&self, encoder: &mut wgpu::CommandEncoder, target: u32, minimum: u32) -> Option<u32> {
        if self.gpu_only_checkpoints { return None; }
        let size = self.checkpoint_size();
        if size == 0 { return None; }
        for tick in (1..=target / CHECKPOINT_INTERVAL).rev().map(|n| n * CHECKPOINT_INTERVAL) {
            if tick <= minimum {break;}
            let path=self.checkpoint_path(tick);
            if std::fs::metadata(&path).ok().is_none_or(|m|m.len()!=size+blake3::OUT_LEN as u64) {continue;}
            let Some(bytes) = disk_cache::read_mapped(&path) else {continue;};
            if bytes.len() as u64 != size {continue;}
            // Allocate every upload before mutating state: optional allocation
            // failure must leave canonical replay's starting state untouched.
            let mut src=0;
            let uploads: Option<Vec<_>>=self.simulation_ranges.iter().map(|&(_,_,count)| {
                let upload=crate::gpu_memory::optional_buffer_init(&self.device,"simulation checkpoint restore",
                    &bytes[src as usize..(src+count) as usize],wgpu::BufferUsages::COPY_SRC);
                src+=count;upload
            }).collect();
            let uploads=uploads?;
            for (&(page,offset,count),upload) in self.simulation_ranges.iter().zip(&uploads) {
                encoder.copy_buffer_to_buffer(upload,0,&self.pages[page],offset,count);
            }
            return Some(tick);
        }
        None
    }
    // Resident and disk snapshots represent the same canonical declared state.
    // Cursor ownership and queue order make restoration safe across frame slots.
    pub(crate) fn plan_requests(&self, cursor: &mut Cursor, times: impl Iterator<Item = vork_time::Request>) -> Result<()> {
        cursor.requested.clear();
        cursor.retention_stride=None;
        if let Some(sim) = &self.simulation {
            for time in times { *cursor.requested.entry(simulation_tick(sim,time)?).or_default() += 1; }
        }
        Ok(())
    }
    pub(crate) fn consume_request(&self, cursor: &mut Cursor, time: impl Into<vork_time::Request>) -> Result<()> {
        if let Some(sim) = &self.simulation {
            let tick=simulation_tick(sim,time)?;
            if let Some(count)=cursor.requested.get_mut(&tick) {
                *count-=1;
                if *count==0 { cursor.requested.remove(&tick); }
            }
        }
        Ok(())
    }
    pub(crate) fn has_exposure_outputs(&self) -> bool {
        !self.exposure_ranges.is_empty()
    }

    /// Admit all output buffers before advancing. Under memory pressure the
    /// caller can use the ordinary seek path with the original sample requests.
    pub(crate) fn allocate_exposure(
        &self, current: &BTreeSet<ComputeTimeKey>, previous: &BTreeSet<ComputeTimeKey>,
        canonical: ComputeTimeKey,
    ) -> Option<Exposure> {
        let mut snapshots = std::collections::BTreeMap::new();
        if current.len() > 1 {
            for key in current {
                let buffers = self.exposure_ranges.iter().map(|page| {
                    crate::gpu_memory::retention_buffer(&self.device, &wgpu::BufferDescriptor {
                        label: Some("exposure producer columns"), size: page.bytes,
                        usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                }).collect::<Option<Vec<_>>>()?;
                snapshots.insert(key.clone(), buffers);
            }
        }
        let mut previous_placement = std::collections::BTreeMap::new();
        let size = self.exposure_placement_ranges.iter().map(|range| range.2).sum::<u64>();
        if size != 0 {
            for key in previous.difference(current) {
                let buffer = self.retain_placement_columns("exposure producer columns", size)?;
                previous_placement.insert(key.clone(), buffer);
            }
        }
        Some(Exposure { snapshots, previous_placement, canonical, presented: None })
    }
    pub(crate) fn save_exposure_sample(
        &self, encoder: &mut wgpu::CommandEncoder, exposure: &Exposure, key: &ComputeTimeKey,
    ) {
        if let Some(buffers) = exposure.snapshots.get(key) {
            for (page, buffer) in self.exposure_ranges.iter().zip(buffers) {
                for range in &page.ranges {
                    encoder.copy_buffer_to_buffer(&self.pages[page.page], range.offset, buffer, range.packed, range.size);
                }
            }
        } else if let Some(buffer) = exposure.previous_placement.get(key) {
            self.copy_placement_to(encoder, buffer, &self.exposure_placement_ranges);
        }
    }
    fn copy_exposure_sample(
        &self, encoder: &mut wgpu::CommandEncoder, exposure: &Exposure,
        key: &ComputeTimeKey, reader: ExposureRead,
    ) {
        for (page, buffer) in self.exposure_ranges.iter().zip(&exposure.snapshots[key]) {
            for range in page.ranges.iter().filter(|range| match reader {
                ExposureRead::Geometry => range.geometry,
                ExposureRead::Frame => range.frame,
            }) {
                encoder.copy_buffer_to_buffer(buffer, range.packed, &self.pages[page.page], range.offset, range.size);
            }
        }
    }
    fn publish_sample(&self, cursor: &mut Cursor, previous: &ComputeTimeKey, current: &ComputeTimeKey) {
        if previous.pose != current.pose {
            if let Some(takes) = &self.takes { takes.publish_sources(cursor); }
        }
        for dispatch in self.dispatches.iter().filter(|dispatch| match dispatch.schedule {
            ComputeSchedule::Install => false,
            ComputeSchedule::Simulation => previous.tick != current.tick,
            ComputeSchedule::Frame => previous.frame != current.frame
                || (dispatch.samples_position && previous.pose != current.pose),
        }) {
            dispatch.publish(cursor);
        }
    }
    /// Select presentation columns for this command stream. The caller restores
    /// the canonical columns after the final read of the selected sample.
    pub(crate) fn select_exposure_sample(
        &self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor, time: &vork_time::Request, reader: ExposureRead,
    ) -> Result<bool> {
        let key = self.request_key(time)?;
        let mut exposure = cursor.exposure.take().context("missing producer exposure")?;
        let previous = exposure.presented.as_ref().unwrap_or(&exposure.canonical);
        let restore = exposure.canonical != key;
        if restore { self.copy_exposure_sample(encoder, &exposure, &key, reader); }
        self.publish_sample(cursor, previous, &key);
        exposure.presented = Some(key);
        cursor.exposure = Some(exposure);
        Ok(restore)
    }
    pub(crate) fn restore_exposure_canonical(
        &self, encoder: &mut wgpu::CommandEncoder, cursor: &Cursor, reader: ExposureRead,
    ) {
        let exposure = cursor.exposure.as_ref().unwrap();
        self.copy_exposure_sample(encoder, exposure, &exposure.canonical, reader);
    }
    pub(crate) fn select_exposure_previous(
        &self, encoder: &mut wgpu::CommandEncoder, cursor: &Cursor, time: &vork_time::Request,
    ) -> Result<()> {
        let key = self.request_key(time)?;
        let exposure = cursor.exposure.as_ref().unwrap();
        self.snapshot_placement_previous(encoder);
        if key == exposure.canonical || self.exposure_placement_ranges.is_empty() { return Ok(()); }
        if let Some(buffer) = exposure.previous_placement.get(&key) {
            self.copy_placement_to_previous(encoder, buffer, &self.exposure_placement_ranges);
            return Ok(());
        }
        for (page, buffer) in self.exposure_ranges.iter().zip(&exposure.snapshots[&key]) {
            for range in &page.ranges {
                if self.exposure_placement_ranges.contains(&(page.page, range.offset, range.size)) {
                    encoder.copy_buffer_to_buffer(buffer, range.packed, &self.previous[page.page], range.offset, range.size);
                }
            }
        }
        Ok(())
    }
    /// Historical placement is a sampled output, not another solver advance.
    pub(crate) fn plan_placement_requests(&self, cursor: &mut Cursor, times: &[vork_time::Request], cut: bool) -> Result<()> {
        let previous=times.iter().map(|time|if cut {Ok(time.clone())}else{time.previous(self.rate)})
            .collect::<Result<Vec<_>>>()?;
        let wanted=times.iter().chain(&previous).map(|time|self.request_key(time)).collect::<Result<BTreeSet<_>>>()?;
        cursor.placement_history.retain(|key,cache|wanted.contains(key) && cache.is_resident());
        self.plan_requests(cursor,times.iter().chain(&previous).cloned())
    }
    fn placement_history_buffer(&self, cursor: &Cursor) -> Option<wgpu::Buffer> {
        let size=self.placement_ranges.iter().map(|range|range.2).sum::<u64>();
        if size==0 || size>self.device.limits().max_buffer_size {return None;}
        let headroom=cursor.placement_history.values().find_map(|cache|cache.get()
            .and_then(|buffer|crate::residency::buffer_available(&self.device,&buffer)));
        if headroom.is_some_and(|free|free<size) {return None;}
        self.retain_placement_columns("historical placement columns", size)
    }
    fn retain_placement_columns(&self, label: &str, size: u64) -> Option<wgpu::Buffer> {
        if size > self.device.limits().max_buffer_size { return None; }
        crate::gpu_memory::retention_buffer(&self.device, &wgpu::BufferDescriptor {
            label: Some(label), size,
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        })
    }
    fn copy_placement_to(&self, encoder: &mut wgpu::CommandEncoder, buffer: &wgpu::Buffer, ranges: &[(usize, u64, u64)]) {
        let mut destination=0;
        for &(page, offset, size) in ranges {
            encoder.copy_buffer_to_buffer(&self.pages[page], offset, buffer, destination, size);
            destination += size;
        }
    }
    fn copy_placement_to_previous(&self, encoder: &mut wgpu::CommandEncoder, buffer: &wgpu::Buffer, ranges: &[(usize, u64, u64)]) {
        let mut source=0;
        for &(page, offset, size) in ranges {
            encoder.copy_buffer_to_buffer(buffer, source, &self.previous[page], offset, size);
            source += size;
        }
    }
    fn save_placement_history(&self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor, key: ComputeTimeKey, buffer: wgpu::Buffer) {
        self.copy_placement_to(encoder, &buffer, &self.placement_ranges);
        let cache=crate::residency::Cache::new(&crate::gpu_memory::ledger(&self.device));
        let bytes = buffer.size();
        cache.insert(buffer,bytes);
        cursor.placement_history.insert(key,cache);
    }
    pub(crate) fn retain_placement_history(&self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor, time: &vork_time::Request) -> Result<()> {
        let key=self.request_key(time)?;
        if cursor.placement_history.get(&key).is_some_and(|cache|cache.is_resident()) {return Ok(());}
        if let Some(buffer)=self.placement_history_buffer(cursor) {self.save_placement_history(encoder,cursor,key,buffer);}
        Ok(())
    }
    pub(crate) fn restore_placement_history(&self, encoder: &mut wgpu::CommandEncoder, cursor: &Cursor, time: &vork_time::Request) -> Result<bool> {
        let Some(buffer)=cursor.placement_history.get(&self.request_key(time)?).and_then(|cache|cache.get()) else {return Ok(false);};
        self.copy_placement_to_previous(encoder, &buffer, &self.placement_ranges);
        Ok(true)
    }
    /// Gather missing historical columns in clock order before current shutter
    /// evaluation. Cache hits never move the canonical simulation/frame cursor.
    pub(crate) fn prepare_placement_history(&self, r: &Renderer, cursor: &mut Cursor, times: &[vork_time::Request], cut: bool, checkpoint: &mut Option<Checkpoint>) -> Result<()> {
        if cut {return Ok(());}
        let mut times=times.iter().map(|time| {
            let previous=time.previous(self.rate)?;
            Ok((previous.exact()?,previous))
        }).collect::<Result<Vec<_>>>()?;
        times.sort_by(|a,b|a.0.compare(&b.0));
        let mut encoder=r.device.create_command_encoder(&Default::default());
        for (_,time) in times {
            let key=self.request_key(&time)?;
            if cursor.placement_history.get(&key).is_some_and(|cache|cache.is_resident()) {continue;}
            // A residency miss falls back at the consumer, without first doing
            // an unretainable historical replay in this preparation pass.
            let Some(buffer)=self.placement_history_buffer(cursor) else {continue;};
            let saved=self.advance_with(&mut encoder,cursor,&time,|encoder| {
                let next=r.device.create_command_encoder(&Default::default());
                crate::command_finish::Segments::submit(&r.queue,std::mem::replace(encoder,next));
            })?;
            if checkpoint.is_none() {*checkpoint=saved;}
            self.save_placement_history(&mut encoder,cursor,key,buffer);
        }
        crate::command_finish::Segments::submit(&r.queue,encoder);
        Ok(())
    }
    fn restore_resident(&self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor, target: u32) -> Option<u32> {
        let minimum = cursor.simulation.filter(|&tick|tick<=target);
        let (index, _) = cursor.resident.iter().enumerate()
            .filter(|(_, (tick, cache))| minimum.is_none_or(|minimum|*tick>minimum) && *tick <= target && cache.is_resident())
            .max_by_key(|(_, (tick, _))| *tick)?;
        let entry=cursor.resident.remove(index)?;
        let buffer=entry.1.get()?;
        let mut src=0;
        for &(page,offset,bytes) in &self.simulation_ranges {
            encoder.copy_buffer_to_buffer(&buffer,src,&self.pages[page],offset,bytes);src+=bytes;
        }
        let tick=entry.0;
        cursor.resident.push_back(entry);
        Some(tick)
    }
    fn retain_resident(&self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor, target: u32) {
        if !cursor.requested.contains_key(&target) { return; }
        cursor.resident.retain(|(_,cache)|cache.is_resident());
        if cursor.resident.iter().any(|(tick,_)|*tick==target) {return;}
        let size=self.checkpoint_size();
        if size==0 || size>self.device.limits().max_buffer_size {return;}
        let headroom=cursor.resident.iter().find_map(|(_,cache)|cache.get()
            .and_then(|buffer|crate::residency::buffer_available(&self.device,&buffer)));
        if cursor.retention_stride.is_none() {
            if let Some(free)=headroom {
                let capacity=(free/size).saturating_add(cursor.resident.len() as u64).max(1);
                let first=*cursor.requested.first_key_value().unwrap().0;
                let last=*cursor.requested.last_key_value().unwrap().0;
                cursor.retention_stride=Some(if cursor.requested.len() as u64<=capacity {1} else {
                    (u64::from(last-first)+1).div_ceil(capacity).clamp(1,u64::from(u32::MAX)) as u32
                });
            }
        }
        // Preserve prefixes across the exposure when every tick cannot fit.
        // The first retained request supplies the heap identity and an anchor.
        if target%cursor.retention_stride.unwrap_or(1)!=0
            && cursor.requested.first_key_value().is_none_or(|(&first,_)|target!=first) {return;}
        // Copies and consumers use the same ordered queue. A retired request's
        // buffer can be overwritten after its previous restore, without a wait.
        let reusable=cursor.resident.iter().position(|(tick,_)|!cursor.requested.contains_key(tick))
            .and_then(|index|cursor.resident.remove(index))
            .and_then(|(_,cache)|cache.take()).and_then(|buffer|std::sync::Arc::try_unwrap(buffer).ok());
        let buffer = reusable.or_else(|| {
            // A successful virtual allocation does not guarantee that queued
            // copies can commit it. Check the identified native heap first.
            if headroom.is_some_and(|free|free<size) {return None;}
            crate::gpu_memory::retention_buffer(&self.device,&wgpu::BufferDescriptor {
                label:Some("resident simulation checkpoint"),size,
                usage:wgpu::BufferUsages::COPY_SRC|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false,
            })
        });
        let Some(buffer)=buffer else {return;};
        let cache=crate::residency::Cache::new(&crate::gpu_memory::ledger(&self.device));
        let mut dst=0;
        for &(page,offset,bytes) in &self.simulation_ranges {
            encoder.copy_buffer_to_buffer(&self.pages[page],offset,&buffer,dst,bytes);dst+=bytes;
        }
        cache.insert(buffer,size);
        cursor.resident.push_back((target,cache));
    }
    fn checkpoint(&self, encoder: &mut wgpu::CommandEncoder, tick: u32) -> Option<Checkpoint> {
        if self.gpu_only_checkpoints { return None; }
        let size = self.checkpoint_size();
        if size == 0 {return None;}
        // Match retained storage ranges: page size is transfer granularity, not
        // a checkpoint or scene-size ceiling. Avoid a monolithic pinned allocation.
        // No copies are recorded until every page has been admitted. Unknown
        // or unrelated heap telemetry cannot suppress a viable disk checkpoint.
        let buffers=crate::gpu_memory::optional_pages(self.simulation_ranges.len(), |index| {
            let count=self.simulation_ranges[index].2;
            crate::gpu_memory::retention_buffer(&self.device,&wgpu::BufferDescriptor {
                label:Some("simulation checkpoint staging"),size:count,
                usage:wgpu::BufferUsages::COPY_DST|wgpu::BufferUsages::MAP_READ,mapped_at_creation:false,
            })
        }, |index,buffer| {
            let (page,offset,count)=self.simulation_ranges[index];
            encoder.copy_buffer_to_buffer(&self.pages[page],offset,buffer,0,count);
        })?;
        Some(Checkpoint {buffers,path:self.checkpoint_path(tick)})
    }
    #[cfg(test)]
    fn advance(&self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor, time: impl Into<vork_time::Request>) -> Result<Option<Checkpoint>> {
        self.advance_with(encoder, cursor, time, |_| {})
    }
    pub(crate) fn advance_with(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        cursor: &mut Cursor,
        time: impl Into<vork_time::Request>,
        boundary: impl FnMut(&mut wgpu::CommandEncoder),
    ) -> Result<Option<Checkpoint>> {
        self.advance_paged(encoder,cursor,time,constants::SCENE_BUFFER_PAGE_BYTES as u64,boundary)
    }
    /// Use the existing cursor while refreshing external geometry at canonical
    /// dispatch times. Installation receives the same sampler separately.
    pub(crate) fn advance_observing(
        &self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor,
        time: impl Into<vork_time::Request>,
        boundary: impl FnMut(&mut wgpu::CommandEncoder),
        sample: Option<&mut InputSampler<'_>>,
        observe: impl FnMut(&mut wgpu::CommandEncoder,u32),
    ) -> Result<Option<Checkpoint>> {
        self.advance_paged_sampling(encoder,cursor,time,constants::SCENE_BUFFER_PAGE_BYTES as u64,boundary,sample,observe)
    }
    fn advance_paged(
        &self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor,
        time: impl Into<vork_time::Request>, upload_page_bytes: u64,
        boundary: impl FnMut(&mut wgpu::CommandEncoder),
    ) -> Result<Option<Checkpoint>> {
        self.advance_paged_sampling(encoder,cursor,time,upload_page_bytes,boundary,None,|_,_| {})
    }
    fn sample_inputs(&self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor, time: &vork_time::Request) -> Result<()> {
        if let Some(takes) = self.takes.as_ref().filter(|takes| takes.canonical_inputs) {
            takes.upload(time, &self.device, encoder, cursor)?;
        }
        if let Some(inputs) = &self.geometry_inputs { inputs.sample(encoder, time)?; }
        Ok(())
    }
    fn present_takes(&self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor, time: &vork_time::Request) -> Result<()> {
        if let Some(takes) = &self.takes { takes.upload(time, &self.device, encoder, cursor)?; }
        Ok(())
    }
    /// Refresh read-only geometry inputs before a canonical dispatch group.
    /// Sampling happens at the tick's left endpoint, including replay; observing
    /// happens after the group. Neither callback owns or advances a clock.
    fn advance_paged_sampling(
        &self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor,
        time: impl Into<vork_time::Request>, upload_page_bytes: u64,
        mut boundary: impl FnMut(&mut wgpu::CommandEncoder),
        mut sample: Option<&mut InputSampler<'_>>,
        mut observe: impl FnMut(&mut wgpu::CommandEncoder,u32),
    ) -> Result<Option<Checkpoint>> {
        let time=time.into();
        let sample_key = self.request_key(&time)?;
        if cursor.posed_sample.as_ref() == Some(&sample_key) { self.present_takes(encoder, cursor, &time)?; return Ok(None); }
        if let Some(group) = &mut cursor.replay_group {
            // Keep queued ticks across interleaved nominal frame passes.
            group.begin_advance();
        }
        let posed_ranges = || self.frame_ranges.iter().filter_map(|r| r.before_pose.as_ref().map(|before| (r,before)));
        if cursor.posed_sample.take().is_some() {
            for ((range,_), nominal) in posed_ranges().zip(&cursor.nominal_pose) {
                encoder.copy_buffer_to_buffer(nominal, 0, &self.pages[range.page], range.offset, range.bytes);
            }
            for dispatch in self.dispatches.iter().filter(|d| d.samples_position && d.schedule == ComputeSchedule::Frame) {
                dispatch.publish(cursor);
            }
        }
        // Independent schedules can finish all solver work up front. Dependent
        // frame replay instead requests the solver state at each grid point.
        let mut checkpoint = None;
        if !self.frame_reads_simulation {
            self.advance_simulation(encoder, cursor, &time, upload_page_bytes,
                &mut boundary, &mut sample, &mut observe, &mut checkpoint)?;
        }
        if !self.dispatches.iter().any(|d| d.schedule == ComputeSchedule::Frame) {
            self.present_takes(encoder, cursor, &time)?;
            return Ok(checkpoint);
        }
        let frame=nominal_frame(&time,self.rate,self.frames)?;

        if cursor.frame.is_some_and(|last| frame < last) {
            for range in &self.frame_ranges {
                let (source, start) = range.installed.as_ref().map_or((&self.initial[range.page], range.offset), |seed| (seed, 0));
                encoder.copy_buffer_to_buffer(source, start, &self.pages[range.page], range.offset, range.bytes);
            }
            for name in &self.frame_sources { cursor.publish_source(name); }
            if self.dispatches.iter().any(|d| d.schedule == ComputeSchedule::Frame && d.writes_placement) {
                cursor.publish_placement();
            }
            cursor.frame = None;
        }
        let start = cursor.frame.map_or(0, |f| f + 1);
        for step in start..=frame {
            let frame_time = vork_time::Request::Frame(step, self.rate);
            if self.frame_reads_simulation {
                // The solver records whole ticks in ordered compute passes.
                // The frame pass reads the completed state on the same queue,
                // including when a replay boundary submits the last tick.
                self.advance_simulation(encoder, cursor, &frame_time, upload_page_bytes,
                    &mut boundary, &mut sample, &mut observe, &mut checkpoint)?;
            }
            self.sample_inputs(encoder, cursor, &frame_time)?;
            if let Some(sample) = sample.as_mut() {
                sample(encoder, ComputeSchedule::Frame, &frame_time)?;
            }
            self.set_tick(encoder,step,f64::from(step)*self.rate.denominator() as f64/self.rate.numerator() as f64,if step==0 {0.}else{self.rate.denominator() as f64/self.rate.numerator() as f64},0);
            for (range, before) in posed_ranges() {
                encoder.copy_buffer_to_buffer(&self.pages[range.page], range.offset, before, 0, range.bytes);
            }
            self.run(encoder, cursor, ComputeSchedule::Frame, step);
            cursor.frame = Some(step);
        }
        if self.frame_reads_simulation {
            // Direct render consumers and sample-time geometry producers still
            // see the solver at the actual request, including its approached side.
            self.advance_simulation(encoder, cursor, &time, upload_page_bytes,
                &mut boundary, &mut sample, &mut observe, &mut checkpoint)?;
        }
        // A shutter sample sees the same predecessor as its nominal frame. Keep
        // the nominal result for replay so visiting extra samples never integrates
        // another frame of a stateful producer.
        let seconds = time.numeric()?;
        if posed_ranges().next().is_some() && time.exact()? != vork_time::Request::Frame(frame, self.rate).exact()? {
            if cursor.nominal_pose.is_empty() {
                cursor.nominal_pose = posed_ranges().map(|(r,_)| crate::gpu_memory::buffer(&self.device, &wgpu::BufferDescriptor {
                    label: Some("nominal geometry frame state"), size: r.bytes,
                    usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
                })).collect();
            }
            for ((range,before), nominal) in posed_ranges().zip(&cursor.nominal_pose) {
                encoder.copy_buffer_to_buffer(&self.pages[range.page], range.offset, nominal, 0, range.bytes);
                encoder.copy_buffer_to_buffer(before, 0, &self.pages[range.page], range.offset, range.bytes);
            }
            self.sample_inputs(encoder, cursor, &time)?;
            if let Some(sample) = sample.as_mut() { sample(encoder, ComputeSchedule::Frame, &time)?; }
            let dt = if frame == 0 { 0. } else { self.rate.denominator() as f64 / self.rate.numerator() as f64 };
            self.set_tick(encoder, frame, f64::from(seconds), dt, 0);
            self.run_at(encoder, cursor, ComputeSchedule::Frame, seconds, true, &mut |_, _| {});
            cursor.posed_sample = Some(sample_key);
        }
        self.present_takes(encoder, cursor, &time)?;
        Ok(checkpoint)
    }
    fn advance_simulation(
        &self, encoder: &mut wgpu::CommandEncoder, cursor: &mut Cursor,
        time: &vork_time::Request, upload_page_bytes: u64,
        boundary: &mut impl FnMut(&mut wgpu::CommandEncoder),
        sample: &mut Option<&mut InputSampler<'_>>,
        observe: &mut impl FnMut(&mut wgpu::CommandEncoder, u32),
        checkpoint: &mut Option<Checkpoint>,
    ) -> Result<()> {
        if let Some(sim) = &self.simulation {
            let target = simulation_tick(sim, time)?;
            if cursor.simulation == Some(target) {
                self.retain_resident(encoder, cursor, target);
                if cursor.requested.is_empty() { cursor.resident.clear(); }
                return Ok(());
            }
            if let Some(tick) = self.restore_resident(encoder,cursor,target) {
                for name in &sim.state {cursor.publish_source(name);}
                if self.dispatches.iter().any(|d|d.schedule==ComputeSchedule::Simulation && d.writes_placement) {cursor.publish_placement();}
                cursor.simulation=Some(tick);
            }
            if cursor.simulation.is_some_and(|last| target < last) {
                self.sample_inputs(encoder, cursor, &vork_time::Request::Tick(0, sim.t0.clone(), sim.dt.clone()))?;
                if let Some(sample) = sample.as_mut() {
                    sample(encoder, ComputeSchedule::Install, &vork_time::Request::Tick(0, sim.t0.clone(), sim.dt.clone()))?;
                }
                for &(page, offset, bytes) in &self.simulation_ranges {
                    encoder.copy_buffer_to_buffer(&self.initial[page], offset, &self.pages[page], offset, bytes);
                }
                for name in &sim.state { cursor.publish_source(name); }
                if self.dispatches.iter().any(|d| d.schedule == ComputeSchedule::Simulation && d.writes_placement) { cursor.publish_placement(); }
                self.set_tick(encoder, 0, sim.t0.as_f64(), 0., sim.seed);
                self.run_named(encoder, cursor, &sim.init, sim.t0.as_f64() as f32, &mut |encoder, ordinal| if ordinal > 0 {boundary(encoder)});
                cursor.simulation = None;
            }
            if let Some(tick) = self.restore_checkpoint(encoder, target, cursor.simulation.unwrap_or(0)) {
                for name in &sim.state { cursor.publish_source(name); }
                if self.dispatches.iter().any(|d| d.schedule == ComputeSchedule::Simulation && d.writes_placement) { cursor.publish_placement(); }
                cursor.simulation = Some(tick);
            }
            self.retain_resident(encoder,cursor,cursor.simulation.unwrap_or(0));
            let mut group=cursor.replay_group.take().unwrap_or_else(||ReplayGroup::new(cursor.replay_cost.value()));
            group.tick_ms=cursor.replay_cost.value();
            let mut upload: Option<ReplayUpload>=None;
            let dispatches=self.named_dispatches(&sim.steps);
            for step in cursor.simulation.unwrap_or(0)..target {
                #[cfg(test)] { cursor.replay_ticks += 1; }
                if group.tick_ms.is_none() {
                    if let Some(cost)=cursor.replay_cost.value() {group=ReplayGroup::new(Some(cost));}
                }
                let probe=if matches!(cursor.replay_cost,ReplayCost::Unknown) {
                    cursor.replay_cost=ReplayCost::Measured(None);
                    self.device.features().contains(wgpu::Features::TIMESTAMP_QUERY).then(||TickProbe::new(&self.device,dispatches))
                } else {None};
                if upload.as_ref().is_none_or(|page|step>=page.end) {
                    // Materialize only the next measured group; the upload
                    // policy below bounds bytes independently of the clock.
                    let count=group.target;
                    upload=Some(self.replay_upload(sim,step,target.min(step.saturating_add(count)),upload_page_bytes));
                }
                let page=upload.as_ref().unwrap();
                self.sample_inputs(encoder, cursor, &vork_time::Request::Tick(step, sim.t0.clone(), sim.dt.clone()))?;
                if let Some(sample) = sample.as_mut() {
                    sample(encoder, ComputeSchedule::Simulation, &vork_time::Request::Tick(step, sim.t0.clone(), sim.dt.clone()))?;
                }
                encoder.copy_buffer_to_buffer(&page.buffer,page.offset(step),&self.tick,0,16);
                // A tick may itself exceed the submission budget (Water's 300
                // dispatches take over a second on an L4): cut inside it.
                let costs=cursor.replay_cost.dispatch_ms(dispatches);
                self.run_named_uploaded(encoder, cursor, &sim.steps, (sim.t0.as_f64() + f64::from(step) * sim.dt.as_f64()) as f32,Some((page,step)),probe.as_ref(),
                    &mut |encoder, ordinal| if group.charge(costs.as_ref().and_then(|c|c.get(ordinal).copied()), ordinal==0) {boundary(encoder)});
                cursor.simulation = Some(step + 1);
                if let Some(probe)=probe {cursor.replay_cost=probe.resolve(encoder,self.timestamp_period);}
                observe(encoder,step+1);
                self.retain_resident(encoder,cursor,step+1);
                if step + 1 == target / CHECKPOINT_INTERVAL * CHECKPOINT_INTERVAL && step + 1 > 0 {
                    if let Some(saved) = self.checkpoint(encoder, step + 1) { *checkpoint = Some(saved); }
                }
                if group.tick() {boundary(encoder);group.finished();}
            }
            cursor.replay_group=Some(group);
            cursor.simulation = Some(target);
            self.retain_resident(encoder,cursor,target);
            if cursor.requested.is_empty() { cursor.resident.clear(); }
        }
        Ok(())
    }
    /// Snapshot an explicitly requested output pose, never an incidental producer
    /// tick. The submission owner holds the single cursor lock through the copy,
    /// subsequent current-pose evaluation and bridge consumption.
    pub(crate) fn snapshot_placement_previous(&self, encoder: &mut wgpu::CommandEncoder) {
        for &(page, offset, size) in &self.placement_ranges {
            encoder.copy_buffer_to_buffer(&self.pages[page], offset, &self.previous[page], offset, size);
        }
    }
    pub(crate) fn commands(r: &Renderer, draws: &[install::Draw]) -> wgpu::Buffer {
        let args: Vec<_> = draws
            .iter()
            .map(|draw| wgpu::util::DrawIndexedIndirectArgs {
                index_count: draw.count,
                instance_count: draw.instances.len() as u32,
                first_index: 0,
                base_vertex: 0,
                first_instance: draw.instances.start,
            })
            .collect();
        let empty = wgpu::util::DrawIndexedIndirectArgs::default();
        init(
            &r.device,
            "compute draw commands",
            if args.is_empty() {
                bytemuck::bytes_of(&empty)
            } else {
                bytemuck::cast_slice(&args)
            },
            wgpu::BufferUsages::INDIRECT
                | wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC,
        )
    }
    pub(crate) fn slot(
        &self,
        r: &Renderer,
        s: &InstalledScene,
        objects: &wgpu::Buffer,
        commands: wgpu::Buffer,
    ) -> Result<Slot> {
        ensure!(
            r.device
                .features()
                .contains(wgpu::Features::INDIRECT_FIRST_INSTANCE),
            "compute instances require INDIRECT_FIRST_INSTANCE"
        );
        let parent_values: Vec<_> = self
            .instances
            .iter()
            .map(|instance| s.objects[s.draws[instance.draw].instances.start as usize])
            .collect();
        let parents = init(
            &r.device,
            "compute parent objects",
            bytemuck::cast_slice(&parent_values),
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
        );
        let count = self.named_pages;
        let (map_pipeline, pipeline, groups, indices) = self
            .bridge
            .as_ref()
            .context("missing installed instance bridge")?;
        let mut owners = BTreeSet::new();
        let words = self.instances.iter().filter(|i| i.ids.is_some() && owners.insert(i.node))
            .map(|i| 4*u64::from(i.capacity).next_power_of_two()).sum::<u64>() + 2;
        ensure!(words*4 <= u64::from(r.device.limits().max_storage_buffer_binding_size), "instance identity table exceeds storage binding capacity");
        let errors=r.device.create_buffer(&wgpu::BufferDescriptor {label:Some("compute placement receipt and identity tables"),size:words*4,usage:wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        let error_readback=r.device.create_buffer(&wgpu::BufferDescriptor {label:Some("compute placement errors readback"),size:8,usage:wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        let mut map = None;
        let mut binds = Vec::new();
        for output in [&commands] {
            let mut entries = Vec::new();
            for i in 0..count {
                entries.push(entry(i as u32, self.pages[i].as_entire_binding()));
                entries.push(entry(
                    (count + i) as u32,
                    self.previous[i].as_entire_binding(),
                ));
            }
            entries.push(entry((count * 2) as u32, parents.as_entire_binding()));
            entries.push(entry((count * 2 + 1) as u32, objects.as_entire_binding()));
            entries.push(entry((count * 2 + 2) as u32, output.as_entire_binding()));
            entries.push(entry((count * 2 + 3) as u32, indices.as_entire_binding()));
            entries.push(entry((count * 2 + 4) as u32, errors.as_entire_binding()));
            map = map_pipeline.as_ref().map(|p| (p.clone(), r.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("map instance identities"), layout: &p.get_bind_group_layout(0), entries: &entries,
            })));
            binds.push(r.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("compute instance bridge"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &entries,
            }));
        }
        Ok(Slot {
            parents, errors, error_readback, map,
            pipeline: pipeline.clone(),
            binds,
            groups: *groups,
            width: (*groups).min(r.device.limits().max_compute_workgroups_per_dimension),
            objects: self
                .instances
                .iter()
                .map(|i| s.draws[i.draw].instances.clone())
                .collect(),
        })
    }
    pub(crate) fn prepare_bridge(
        &mut self,
        r: &Renderer,
        draws: &[install::Draw],
        objects: &[Object],
    ) -> Result<()> {
        if self.has_instances() {
            self.bridge = Some(self.build_bridge(r, draws, objects)?);
        }
        Ok(())
    }
    fn build_bridge(
        &self,
        r: &Renderer,
        draws: &[install::Draw],
        objects: &[Object],
    ) -> Result<(
        Option<wgpu::ComputePipeline>,
        wgpu::ComputePipeline,
        u32,
        wgpu::Buffer,
    )> {
        let mut code = String::from(FINITE_WGSL);
        let count = self.named_pages;
        let storage_limit=crate::pipelines::scalar_storage_limit(&r.device.limits(),r.adapter_info.backend==wgpu::Backend::Metal,0);
        ensure!(
            2 * count as u32 + 5 <= storage_limit,
            crate::gpu_memory::device_limit("compute instance bridge", format_args!("{} storage bindings",2*count+5), format_args!("{} storage bindings",storage_limit), "reduce compute buffer pool size or the number of named buffers")
        );
        for i in 0..count {
            writeln!(
                code,
                "@group(0) @binding({}) var<storage,read> current_{i}:array<u32>;\n@group(0) @binding({}) var<storage,read> previous_{i}:array<u32>;",
                i,
                count + i
            )?;
        }
        code.push_str("struct Object { model:mat4x4<f32>, previous_model:mat4x4<f32>, next_model:mat4x4<f32>, opacity:vec4<f32>, material_index:vec4<u32>, metadata:vec4<u32> };\nstruct Args { indices:u32, instances:u32, first:u32, base:i32, object:u32 };\n");
        code.push_str(&crate::object_abi::wgsl("GpuObject"));
        code.push_str("fn affine_rows(m:mat4x4<f32>)->mat3x4<f32> { let t=transpose(m); return mat3x4<f32>(t[0],t[1],t[2]); }\n");
        writeln!(
            code,
            "@group(0) @binding({}) var<storage,read> parents:array<Object>;\n@group(0) @binding({}) var<storage,read_write> objects:array<GpuObject>;\n@group(0) @binding({}) var<storage,read_write> commands:array<Args>;",
            count * 2,
            count * 2 + 1,
            count * 2 + 2
        )?;
        writeln!(
            code,
            "@group(0) @binding({}) var<storage,read> source_indices:array<u32>;",
            count * 2 + 3
        )?;
        let mut indices: Vec<u32> = self
            .instances
            .iter()
            .flat_map(|instance| {
                instance
                    .indices
                    .iter()
                    .zip(draws[instance.draw].instances.clone())
                    .flat_map(|(&source, object)| {
                        [source, objects[object as usize].opacity[1] as u32, objects[object as usize].metadata[2]]
                    })
            })
            .collect();
        // Draws can partition one instance table by animation phase. The
        // previous row's draw owns its sampled parent at the previous time.
        let mut parents_by_node = std::collections::BTreeMap::new();
        for (parent, instance) in self.instances.iter().enumerate().filter(|(_,i)|i.ids.is_some()) {
            let base = *parents_by_node.entry(instance.node).or_insert_with(|| {
                let base = indices.len();
                indices.resize(base + instance.capacity as usize, parent as u32);
                base
            });
            for &row in &instance.indices { indices[base + row as usize] = parent as u32; }
        }
        let indices = init(
            &r.device,
            "compute source instance indices",
            bytemuck::cast_slice(&indices),
            wgpu::BufferUsages::STORAGE,
        );
        writeln!(code,"@group(0) @binding({}) var<storage,read_write> placement_errors:array<atomic<u32>>;",count*2+4)?;
        let mut mapping = String::new();
        let mut next_table = 2u64;
        let mut tables = std::collections::BTreeMap::new();
        if self.instances.iter().any(|i| i.ids.is_some()) { code.push_str(crate::row_identity::HASH); }
        let mut offset = 0;
        for instance in &self.instances {
            // Pose/material grouping partitions the original transform domain.
            writeln!(
                code,
                "fn source_{}(i:u32)->u32 {{ return source_indices[({offset}u+i)*3u]; }}",
                instance.draw
            )?;
            offset += instance.indices.len();
            for previous in [false, true] {
                let prefix = if previous { "previous" } else { "current" };
                if let Some(ids) = &instance.ids {
                    writeln!(code,"fn id_{prefix}_{}(row:u32)->u32 {{",instance.draw)?;
                    for span in &ids.spans {
                        writeln!(code,"if(row>={}u && row<{}u) {{return {prefix}_{}[{}u+row-{}u];}}",span.first,span.first+span.count,span.page,span.offset,span.first)?;
                    }
                    code.push_str("return 0u;}\n");
                }
                for (column, binding) in instance.trs.iter().enumerate() {
                    if let Some(binding) = binding {
                        writeln!(code,"fn load_{prefix}_draw_{}_{}(word:u32)->f32 {{",instance.draw,column)?;
                        for span in &binding.spans {
                            let first = span.first * binding.width;
                            let end = (span.first + span.count) * binding.width;
                            writeln!(code,"if(word >= {first}u && word < {end}u) {{ return bitcast<f32>({prefix}_{}[{}u+word-{first}u]); }}",span.page,span.offset)?;
                        }
                        code.push_str("return 0.; }\n");
                    }
                }
                let vector = |column:usize,width:u32,default:&str| {
                    if instance.trs[column].is_none() { return default.to_owned(); }
                    format!("vec{width}<f32>({})",(0..width).map(|component|
                        format!("load_{prefix}_draw_{}_{}(i*{width}u+{component}u)",instance.draw,column)).collect::<Vec<_>>().join(","))
                };
                let t=vector(0,3,"vec3<f32>(0.)");
                let q=vector(1,4,"vec4<f32>(0.,0.,0.,1.)");
                let scale=vector(2,3,"vec3<f32>(1.)");
                writeln!(code,"fn matrix_{prefix}_{}(i:u32)->mat4x4<f32> {{
                    let t={t}; let raw_q={q}; let s={scale};
                    let q_length=dot(raw_q,raw_q);
                    if(!finite3(t) || !finite3(s) || !finite4(raw_q) || !finite_f32(q_length) || !(abs(q_length-1.)<=0.001)) {{
                        atomicOr(&placement_errors[0],2u);
                        return mat4x4<f32>(vec4(1.,0.,0.,0.),vec4(0.,1.,0.,0.),vec4(0.,0.,1.,0.),vec4(0.,0.,0.,1.));
                    }}
                    let q=normalize(raw_q);
                    let x=q.x; let y=q.y; let z=q.z; let w=q.w;
                    return mat4x4<f32>(
                        vec4<f32>(vec3<f32>(1.-2.*(y*y+z*z),2.*(x*y+w*z),2.*(x*z-w*y))*s.x,0.),
                        vec4<f32>(vec3<f32>(2.*(x*y-w*z),1.-2.*(x*x+z*z),2.*(y*z+w*x))*s.y,0.),
                        vec4<f32>(vec3<f32>(2.*(x*z+w*y),2.*(y*z-w*x),1.-2.*(x*x+y*y))*s.z,0.),
                        vec4<f32>(t,1.)); }}",instance.draw)?;
            }
        }
        writeln!(code, "fn update(i:u32) {{")?;
        let mut groups = 1;
        let mut id_offset = 0;
        for (parent_index, instance) in self.instances.iter().enumerate() {
            let draw = &draws[instance.draw];
            let capacity = draw.instances.end - draw.instances.start;
            groups = groups.max(capacity.div_ceil(constants::PROGRAM_WORKGROUP));
            let identity = instance.indices.iter().copied().eq(0..capacity);
            let source_live = instance
                .count
                .as_ref()
                .map(|b| {
                    let sp = &b.spans[0];
                    format!(
                        "min(current_{}[{}u],{}u)",
                        sp.page, sp.offset, instance.capacity
                    )
                })
                .unwrap_or(format!("{}u", instance.capacity));
            if let Some(binding)=&instance.count {
                let span=&binding.spans[0];
                writeln!(code,"if(i==0u && current_{}[{}u]>{}u) {{ atomicOr(&placement_errors[0],1u); }}",span.page,span.offset,instance.capacity)?;
            }
            let previous_live=source_live.replace("current_","previous_");
            let prior = if instance.ids.is_some() {
                let slots = 2*u64::from(instance.capacity).next_power_of_two();
                groups = groups.max(instance.capacity.div_ceil(constants::PROGRAM_WORKGROUP));
                let first = !tables.contains_key(&instance.node);
                let table_base = *tables.entry(instance.node).or_insert_with(|| {
                    let base = next_table;
                    next_table += 2*slots;
                    base
                });
                if first { for (prefix, live, base) in [("previous",&previous_live,table_base),("current",&source_live,table_base+slots)] {
                    let read = format!("id_{prefix}_{}",instance.draw);
                    let claim = crate::row_identity::claim("placement_errors",base,slots,&format!("{read}(claim.old_value-1u)"),"atomicOr(&placement_errors[0],4u);");
                    writeln!(mapping,"if(row<{live}) {{let id={read}(row);{claim}}}")?;
                }}
                let other = format!("id_previous_{}(entry-1u)",instance.draw);
                let lookup = crate::row_identity::lookup("placement_errors",table_base,slots,&other,"prior=entry-1u;");
                format!("var prior=0xffffffffu;if(source<{source_live}) {{let id=id_current_{}(source);{lookup}}}",instance.draw)
            } else { "let prior=source;".into() };
            let birth_pose = if instance.ids.is_some() { "mat3x4<f32>()" } else { "value.model" };
            let previous_parent = parents_by_node.get(&instance.node)
                .map_or_else(|| "parent".into(), |base| format!("parents[source_indices[{base}u+prior]]"));
            let live = if identity {
                format!("min({source_live},{capacity}u)")
            } else {
                format!("{capacity}u")
            };
            writeln!(
                code,
                "if(i < {capacity}u) {{ let o={}u+i; let parent=parents[{parent_index}u]; var value:GpuObject; value.opacity=vec2(parent.opacity.x,f32(source_indices[({id_offset}u+i)*3u+1u])); value.material_index=parent.material_index.x; value.metadata=parent.metadata.xy; value.reserved=source_indices[({id_offset}u+i)*3u+2u]; let source=source_{}(i); value.padding=vec2(parent.material_index.y,source); if(source >= {source_live}) {{ value.metadata.y=0u; }} var model=parent.model; if(source < {source_live}) {{ model=parent.model * matrix_current_{}(source); }} if(!finite4(model[0]) || !finite4(model[1]) || !finite4(model[2]) || !finite4(model[3])) {{ atomicOr(&placement_errors[0],2u); value.metadata.y=0u; model=mat4x4<f32>(vec4(1.,0.,0.,0.),vec4(0.,1.,0.,0.),vec4(0.,0.,1.,0.),vec4(0.,0.,0.,1.)); }} value.model=affine_rows(model); value.next_model=affine_rows(model); value.previous_model={birth_pose}; {prior} if(source < {source_live} && prior < {previous_live}) {{ value.previous_model=affine_rows({previous_parent}.previous_model * matrix_previous_{}(prior)); }} let det=dot(model[0].xyz,cross(model[1].xyz,model[2].xyz)); if(!finite_f32(det)) {{ atomicOr(&placement_errors[0],2u); }} if(det==0. || !finite_f32(det)) {{ value.metadata.y=0u; }} objects[o]=value; if(i==0u) {{ commands[{}u].instances={live}; }} }}",
                draw.instances.start, instance.draw, instance.draw, instance.draw, instance.draw
            )?;
            id_offset += instance.indices.len();
        }
        let width = groups.min(r.device.limits().max_compute_workgroups_per_dimension);
        writeln!(
            code,
            "}}\n@compute @workgroup_size({0}) fn vork_entry(@builtin(workgroup_id) group:vec3<u32>, @builtin(local_invocation_index) lane:u32) {{ let g=group.y*{width}u+group.x; if(g<{groups}u) {{ update(g*{0}u+lane); }} }}",
            constants::PROGRAM_WORKGROUP
        )?;
        let mut types = vec![Some(true); count * 2 + 1];
        types.extend([Some(false), Some(false), Some(true), Some(false)]);
        let pipeline = pipeline_layout(r, &code, "compute instance bridge", &types, "vork_entry");
        let map = if mapping.is_empty() {None} else {
            writeln!(code,"@compute @workgroup_size({0}) fn map_ids(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32) {{let row=(g.y*{width}u+g.x)*{0}u+lane;{mapping}}}",constants::PROGRAM_WORKGROUP)?;
            Some(pipeline_layout(r,&code,"map instance identities",&types,"map_ids"))
        };
        Ok((map, pipeline, groups, indices))
    }
}
impl Slot {
    pub(crate) fn parent_offset(&self, object: usize) -> Option<u64> {
        self.objects
            .iter()
            .position(|range| range.start == object as u32)
            .map(|index| (index * std::mem::size_of::<Object>()) as u64)
    }
    pub(crate) fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        if let Some((pipeline, bind)) = &self.map {
            encoder.clear_buffer(&self.errors,8,None);
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0,bind,&[]);
            pass.dispatch_workgroups(self.width,self.groups.div_ceil(self.width),1);
        }
        for bind in &self.binds {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, bind, &[]);
            let groups = self.groups;
            let width = groups.min(self.width);
            pass.dispatch_workgroups(width, groups.div_ceil(width), 1);
        }
    }
}
// Explicit layouts preserve declared bindings even when Slang eliminates unused accessors.
pub(crate) fn pipeline_layout(
    r: &Renderer,
    source: &str,
    label: &str,
    types: &[Option<bool>],
    entry_point: &str,
) -> wgpu::ComputePipeline {
    let bindings: Vec<_> = types.iter().enumerate().map(|(index, ty)| (index as u32, *ty)).collect();
    pipeline_layout_explicit(r, source, label, &bindings, entry_point)
}
fn pipeline_layout_explicit(
    r: &Renderer, source: &str, label: &str, types: &[(u32, Option<bool>)], entry_point: &str,
) -> wgpu::ComputePipeline {
    let entries: Vec<_> = types
        .iter()
        .map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
            binding: *binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: ty.map_or(wgpu::BufferBindingType::Uniform, |read_only| {
                    wgpu::BufferBindingType::Storage { read_only }
                }),
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        })
        .collect();
    let group = r
        .device
        .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &entries,
        });
    let layout = r
        .device
        .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&group)],
            immediate_size: 0,
        });
    let module = crate::timing::shader_module(&r.device, wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    r.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        module: &module,
        entry_point: Some(entry_point),
        compilation_options: Default::default(),
        cache: r.compiler.cache(),
    })
}

// Offset each physical dispatch in the authored thread domain. Every tile is
// independent; the entry guard runs before addition to avoid u32 wrap at the edge.
fn dispatch_tiles(groups: [u32; 3], limit: u32) -> Vec<([u32; 3], [u32; 4])> {
    let mut tiles = Vec::new();
    for z in (0..groups[2]).step_by(limit as usize) {
        for y in (0..groups[1]).step_by(limit as usize) {
            for x in (0..groups[0]).step_by(limit as usize) {
                tiles.push((
                    [
                        (groups[0] - x).min(limit),
                        (groups[1] - y).min(limit),
                        (groups[2] - z).min(limit),
                    ],
                    [x * constants::PROGRAM_WORKGROUP, y, z, 0],
                ));
            }
        }
    }
    tiles
}

fn nominal_frame(time:&vork_time::Request,fps:vork_time::Time,frames:u32)->Result<u32> {
    Ok(time.exact()?.scale(&vork_time::exact::decimal(&fps.to_string())?).floor_clamped(0,i64::from(frames)-1)? as u32)
}

/// Typed element access over the shared tightly packed storage pages.
pub(crate) fn typed_element_accessors(header: &mut String, binding: &str, kind: v2::BufferType, writable: bool) -> Result<()> {
    use vork_scene::v2::BufferType::*;
    let (ty, width, decode, encode) = match kind {
        F32 => ("float", 1, "asfloat", "asuint"),
        I32 => ("int", 1, "asint", "asuint"),
        U32 => ("uint", 1, "", ""),
        Vec2 => ("float2", 2, "asfloat", "asuint"),
        Vec3 => ("float3", 3, "asfloat", "asuint"),
        Vec4 => ("float4", 4, "asfloat", "asuint"),
        Ivec2 => ("int2", 2, "asint", "asuint"),
        Ivec3 => ("int3", 3, "asint", "asuint"),
        Ivec4 => ("int4", 4, "asint", "asuint"),
        Uvec2 => ("uint2", 2, "", ""),
        Uvec3 => ("uint3", 3, "", ""),
        Uvec4 => ("uint4", 4, "", ""),
        Mat4 => ("VorkMat4", 16, "asfloat", "asuint"),
    };
    // Column vectors preserve the scene buffer's column-major matrix layout.
    if matches!(kind, Mat4) && !header.contains("struct VorkMat4") {
        header.push_str("#ifndef VorkMat4_DEFINED\n#define VorkMat4_DEFINED\nstruct VorkMat4 { float4 c0; float4 c1; float4 c2; float4 c3; };\n#endif\n");
    }
    writeln!(
        header,
        "{ty} {binding}_load(uint i) {{ {ty} value; if(i >= {binding}_count) return ({ty})0;"
    )?;
    for word in 0..width {
        let field = if width == 1 {
            String::new()
        } else if width == 16 {
            format!(".c{}[{}]", word / 4, word % 4)
        } else {
            format!("[{word}]")
        };
        writeln!(
            header,
            "value{field} = {decode}(_vork_{binding}_load(i*{width}+{word}));"
        )?;
    }
    writeln!(header, "return value; }}")?;
    if !writable { return Ok(()); }
    writeln!(header, "void {binding}_store(uint i, {ty} value) {{ if(i >= {binding}_count) return;")?;
    for word in 0..width {
        let field = if width == 1 {
            String::new()
        } else if width == 16 {
            format!(".c{}[{}]", word / 4, word % 4)
        } else {
            format!("[{word}]")
        };
        writeln!(
            header,
            "_vork_{binding}_store(i*{width}+{word}, {encode}(value{field}));"
        )?;
    }
    header.push_str("}\n");
    Ok(())
}

#[cfg(all(test, vork_private_tests))]
include!("compute_tests_private.rs");

#[cfg(test)]
#[test]
#[ignore = "GPU phase timing through bench/bench; VORK_WATER_SCENE names the frozen fluid scene"]
fn fluid_step_timing() -> Result<()> {
    let path=PathBuf::from(std::env::var_os("VORK_WATER_SCENE").context("VORK_WATER_SCENE is required")?);
    let scene=Scene::from_json(&std::fs::read(&path)?)?;
    let base=path.parent().unwrap();let r=Renderer::new()?;
    ensure!(r.device.features().contains(wgpu::Features::TIMESTAMP_QUERY),"fluid timing needs GPU timestamps");
    let decoded=buffers::SceneBuffers::decode(&scene,base)?;
    let attrs=ProgramBuffers::install(&r,&scene,&decoded)?;
    let compute=Compute::test_install(&r,&scene,base,Some(&attrs),&[],&[],&[],vork_time::Time::integer(24),1.)?.context("fluid compute")?;
    let sim=compute.simulation.as_ref().context("fluid simulation")?;
    let split=sim.steps.iter().position(|name|name=="marker_advect").context("fluid marker advancement")?+1;
    let mut cursor=compute.cursor.lock().unwrap();r.wait(None)?;
    let mut totals=[0.;2];
    for tick in 0..6 {
        for (phase,names) in [&sim.steps[..split],&sim.steps[split..]].into_iter().enumerate() {
            let mut encoder=r.device.create_command_encoder(&Default::default());
            compute.set_tick(&mut encoder,tick,sim.t0.as_f64()+f64::from(tick)*sim.dt.as_f64(),sim.dt.as_f64(),sim.seed);
            let probe=TickProbe::new(&r.device,compute.named_dispatches(names));
            compute.run_named_uploaded(&mut encoder,&mut cursor,names,(sim.t0.as_f64()+f64::from(tick)*sim.dt.as_f64()) as f32,None,Some(&probe),&mut |_,_| {});
            let mut cost=probe.resolve(&mut encoder,compute.timestamp_period);
            let submission=r.queue.submit([encoder.finish()]);r.wait(Some(submission))?;
            let gpu_ms=cost.value().context("missing fluid phase GPU timestamps")?;
            if tick>0 {totals[phase]+=gpu_ms;}
        }
    }
    // Failed publication is not a fast simulation. Check both generations of
    // the fluid library's receipts before reporting any measurement.
    for (name,element,expected) in [("correction",3,1_f32.to_bits()),("fluid_status",0,0)] {
        let Some(binding)=attrs.bindings.get(name) else {continue};
        let span=binding.spans.iter().find(|span|element>=span.first && element<span.first+span.count).context("fluid timing receipt")?;
        let readback=r.device.create_buffer(&wgpu::BufferDescriptor {label:Some("fluid timing validity"),size:4,usage:wgpu::BufferUsages::MAP_READ|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        let mut encoder=r.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&attrs.storage[span.page as usize],u64::from(span.offset+element-span.first)*4,&readback,0,4);
        let submission=r.queue.submit([encoder.finish()]);let(tx,rx)=std::sync::mpsc::channel();
        readback.map_async(wgpu::MapMode::Read,..,move |value|{let _=tx.send(value);});r.wait(Some(submission))?;rx.recv()??;
        let data=readback.get_mapped_range(..);let actual=u32::from_le_bytes(data[..4].try_into().unwrap());drop(data);readback.unmap();
        ensure!(actual==expected,"{name} refused fluid timing: {actual:#x}");
    }
    eprintln!("FLUID_STEP_TIMING {}",serde_json::json!({"simulation_gpu_ms":totals[0]/5.,"reconstruction_gpu_ms":totals[1]/5.,"step_gpu_ms":(totals[0]+totals[1])/5.,"steps":5,"warmup_steps":1}));
    Ok(())
}

#[cfg(test)]
mod atomic_contract_tests {
    use super::*;
    #[test]
    #[ignore = "requires real GPU and pinned Slang"]
    fn relocated_compute_reuses_code_and_writes_the_new_spans() -> Result<()> {
        let r=Renderer::new()?;
        let mut first=None;
        let tmp=std::env::temp_dir();
        for (base,name,count,padding,page_bytes) in [
            (Path::new("."),"small",8u32,1,128),
            (tmp.as_path(),"large",18u32,9,32),
        ] {
            let mut value=serde_json::json!({
                "version":2,"nodes":[],
                "buffers":{"a":{"type":"u32","dims":[padding,1,1]},"result":{"type":"u32","dims":[count,1,1]}},
                "programs":{}
            });
            value["programs"][name]=serde_json::json!({
                "source":"struct Inputs {}; void compute(ComputeContext c, Inputs i) {result_store(c.id.x,c.id.x+result_dims.x);}",
                "schedule":"install","dispatch":count-1
            });
            value["materials"]=serde_json::json!({(name):{"program":name,"inputs":{"result":{"buffer":"result"}}}});
            let scene=v2::from_test_value(value)?;
            let decoded=buffers::SceneBuffers::decode(&scene,base)?;
            let buffers=ProgramBuffers::install_with_page_limit(&r,&scene,&decoded,page_bytes)?;
            let prepared=prepare(&r,&scene,base,Some(&buffers),&[])?;
            let program=&prepared[&(name.to_owned(),None)];
            let identity=(program.key,program.identity.identity.clone());
            if let Some(first)=&first {assert_eq!(first,&identity);} else {first=Some(identity);}
            let _compute=Compute::install(&r,&scene,base,Some(&buffers),&prepared,None,&[],&[],&[],
                vork_time::Time::integer(24),1.,None,None,None,&[],&Default::default())?;
            let mut result=Vec::new();
            for span in &buffers.bindings["result"].spans {
                result.extend(read_words(&r,&buffers.storage[span.page as usize],u64::from(span.offset)*4,span.count as usize)?);
            }
            let expected=(count..2*count-1).chain([0]).collect::<Vec<_>>();
            assert_eq!(result,expected);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires pinned Slang"]
    fn scalar_atomic_helpers_compile_through_compute_validation() -> Result<()> {
        let layout = AttributeBinding { count: 2, width: 1, spans: vec![
            buffers::AttributeSpan { page: 0, offset: 7, first: 0, count: 1 },
            buffers::AttributeSpan { page: 1, offset: 3, first: 1, count: 1 },
        ] };
        let mut header = String::from(CONTEXT_BINDINGS);
        header.push_str(vork_slang::COMPUTE_PAGE_INTERFACE);
        let mut table=BindingTable::default();
        let record=table.add(&layout,None,&[0,1].into_iter().collect())?;
        address_header(&mut header,"u",record)?;
        address_header(&mut header,"f",record)?;
        atomic_accessors(&mut header,"u",v2::BufferType::U32)?;
        atomic_accessors(&mut header,"f",v2::BufferType::F32)?;
        let source = "struct Inputs {}; void compute(ComputeContext c, Inputs i) {uint j=c.id.x; uint x=u_atomic_add(j,1u); x+=u_atomic_sub(j,1u); x+=u_atomic_min(j,3u); x+=u_atomic_max(j,4u); x+=u_atomic_and(j,7u); x+=u_atomic_or(j,8u); x+=u_atomic_xor(j,1u); x+=u_atomic_exchange(j,9u); x+=u_atomic_compare_exchange(j,9u,x); f_atomic_add(j,float(x));}";
        let compiler=vork_slang::Compiler::discover();
        let artifact=compiler.compile_compute(source,Path::new("atomic-contract.slang"),&header,64)?;
        for pages in [[3,7].into_iter().collect(),[4].into_iter().collect()] {
            let physical=ComputePages::new(&pages,&pages,&pages,&[],true,false);
            let wgsl=format!("{}{}",artifact.wgsl,physical.wgsl());
            let active=used_compute_bindings(&wgsl)?;
            for slot in 0..pages.len() {assert!(active.contains(&(slot as u32+4)));}
        }
        Ok(())
    }
}

#[cfg(test)]
fn read_words(
    r: &Renderer,
    buffer: &wgpu::Buffer,
    byte_offset: u64,
    word_count: usize,
) -> Result<Vec<u32>> {
    // GPU-produced counts can be invalid (including UINT_MAX sentinels).
    // Validate the source range before allocating or recording a readback.
    let bytes = u64::try_from(word_count)?
        .checked_mul(4)
        .context("compute readback size overflow")?;
    ensure!(
        byte_offset % wgpu::COPY_BUFFER_ALIGNMENT == 0,
        "compute readback offset is unaligned"
    );
    ensure!(
        byte_offset.checked_add(bytes).is_some_and(|end| end <= buffer.size()),
        "compute readback range exceeds source buffer: offset={byte_offset}, words={word_count}, size={}",
        buffer.size()
    );
    if bytes == 0 {
        return Ok(Vec::new());
    }
    let read = crate::gpu_memory::buffer(
        &r.device,
        &wgpu::BufferDescriptor {
            label: Some("compute test readback"),
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        },
    );
    let mut encoder = r.device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(buffer, byte_offset, &read, 0, bytes);
    let submission = r.queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    read.slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    r.device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: None,
    })?;
    rx.recv()??;
    let result = bytemuck::cast_slice(&read.slice(..).get_mapped_range()).to_vec();
    read.unmap();
    Ok(result)
}

#[cfg(test)]
#[path = "cloth_tests.rs"]
mod cloth_rim_tests;

#[cfg(test)]
#[path = "compute_declarations_tests.rs"]
mod compute_declarations_tests;

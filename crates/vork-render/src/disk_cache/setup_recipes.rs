//! Device handles and allocation order are process-local. Replace every resource
//! in a submitted descriptor with the digest of the inputs that created it.
use std::io::Write as _;
use std::{collections::{BTreeSet, HashMap}, sync::Mutex};
use blake3::Hash;

#[derive(Default, Debug)]
pub(crate) struct Recorder(Mutex<Recipes>);

#[derive(Default, Debug)]
struct Recipes {
    modules: HashMap<wgpu::ShaderModule, Hash>,
    groups: HashMap<wgpu::BindGroupLayout, Hash>,
    layouts: HashMap<wgpu::PipelineLayout, Hash>,
    pipelines: BTreeSet<[u8; 32]>,
    incomplete: bool,
}

fn digest(input: impl std::fmt::Debug) -> Hash {
    blake3::hash(format!("{input:?}").as_bytes())
}

impl Recorder {
    pub(crate) fn catalogue(&self) -> anyhow::Result<Hash> {
        let recipes = self.0.lock().unwrap();
        anyhow::ensure!(!recipes.incomplete && !recipes.pipelines.is_empty(), "incomplete native pipeline catalogue");
        let mut hash = blake3::Hasher::new();
        for pipeline in &recipes.pipelines { hash.update(pipeline); }
        Ok(hash.finalize())
    }
}

impl wgpu::PipelineObserver for Recorder {
    fn shader(&self, module: &wgpu::ShaderModule, desc: &wgpu::ShaderModuleDescriptor<'_>, checks: wgpu::ShaderRuntimeChecks) {
        let wgpu::ShaderModuleDescriptor { label: _, source } = desc;
        self.0.lock().unwrap().modules.insert(module.clone(), digest((env!("VORK_NAGA_COMPILER"), checks, source)));
    }

    fn passthrough(&self, module: &wgpu::ShaderModule, desc: &wgpu::ShaderModuleDescriptorPassthrough<'_>) {
        let wgpu::ShaderModuleDescriptorPassthrough { label: _, num_workgroups, spirv, dxil, hlsl, metallib, msl, glsl, wgsl } = desc;
        let mut hash = blake3::Hasher::new();
        hash.update(digest(num_workgroups).as_bytes());
        debug_assert!(dxil.is_none() && hlsl.is_none() && glsl.is_none() && wgsl.is_none());
        let code = if cfg!(target_vendor = "apple") {
            [metallib.as_deref(), msl.as_deref().map(str::as_bytes)]
        } else {
            [spirv.as_deref().map(bytemuck::cast_slice), None]
        };
        for input in code {
            hash.update(&(input.map_or(u64::MAX, |bytes| bytes.len() as u64)).to_le_bytes());
            if let Some(bytes) = input { hash.update(bytes); }
        }
        self.0.lock().unwrap().modules.insert(module.clone(), hash.finalize());
    }

    fn group(&self, layout: &wgpu::BindGroupLayout, desc: &wgpu::BindGroupLayoutDescriptor<'_>, variable: bool) {
        let wgpu::BindGroupLayoutDescriptor { label: _, entries } = desc;
        self.0.lock().unwrap().groups.insert(layout.clone(), digest((variable, entries)));
    }

    fn layout(&self, layout: &wgpu::PipelineLayout, desc: &wgpu::PipelineLayoutDescriptor<'_>) {
        let wgpu::PipelineLayoutDescriptor { label: _, bind_group_layouts, immediate_size } = desc;
        let mut recipes = self.0.lock().unwrap();
        let mut groups = Vec::new();
        for group in *bind_group_layouts {
            groups.push(match group {
                None => None,
                Some(group) => {
                    let Some(id) = recipes.groups.get(group) else { recipes.incomplete = true; return };
                    Some(*id)
                }
            });
        }
        recipes.layouts.insert(layout.clone(), digest((immediate_size, groups)));
    }

    fn compute(&self, desc: &wgpu::ComputePipelineDescriptor<'_>) {
        let wgpu::ComputePipelineDescriptor { label: _, layout, module, entry_point, compilation_options, cache: _ } = desc;
        let mut recipes = self.0.lock().unwrap();
        let Some(shader) = recipes.modules.get(*module) else { recipes.incomplete = true; return };
        let id = digest(("compute", shader, layout.map(|key| recipes.layouts.get(key)), entry_point, compilation_options));
        if layout.is_some_and(|key| !recipes.layouts.contains_key(key)) { recipes.incomplete = true; }
        if crate::setup_audit::enabled() {
            let _ = writeln!(std::io::stderr(), "setup pipeline {:?} {id}", desc.label);
        }
        recipes.pipelines.insert(*id.as_bytes());
    }

    fn render(&self, desc: &wgpu::RenderPipelineDescriptor<'_>) {
        let wgpu::RenderPipelineDescriptor { label: _, layout, vertex, primitive, depth_stencil,
            multisample, fragment, multiview_mask, cache: _ } = desc;
        let wgpu::VertexState { module, entry_point, compilation_options, buffers } = vertex;
        let mut recipes = self.0.lock().unwrap();
        let Some(shader) = recipes.modules.get(*module) else { recipes.incomplete = true; return };
        let vertex = digest((shader, entry_point, compilation_options, buffers));
        let fragment = if let Some(wgpu::FragmentState { module, entry_point, compilation_options, targets }) = fragment {
            let Some(shader) = recipes.modules.get(*module) else { recipes.incomplete = true; return };
            Some(digest((shader, entry_point, compilation_options, targets)))
        } else { None };
        let id = digest(("render", layout.map(|key| recipes.layouts.get(key)), vertex, fragment,
            primitive, depth_stencil, multisample, multiview_mask));
        if layout.is_some_and(|key| !recipes.layouts.contains_key(key)) { recipes.incomplete = true; }
        if crate::setup_audit::enabled() {
            let _ = writeln!(std::io::stderr(), "setup pipeline {:?} {id}", desc.label);
        }
        recipes.pipelines.insert(*id.as_bytes());
    }

    fn mesh(&self, _: &wgpu::MeshPipelineDescriptor<'_>) {
        self.0.lock().unwrap().incomplete = true;
    }
}

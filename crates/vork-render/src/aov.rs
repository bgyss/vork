//! AOV resolve uses the same sample weights and retained planar output ring as colour.
use crate::*;

pub(crate) struct Resolve {
    pipeline: wgpu::ComputePipeline,
    bind: wgpu::BindGroup,
    size: [u32;2],
}
impl Resolve {
    pub(crate) fn new(s:&InstalledScene,r:&Renderer,uniform:&wgpu::Buffer,values:&wgpu::Buffer,pixels:&wgpu::Buffer,size:[u32;2],internal:[u32;2],base:u32)->Result<Option<Self>> {
        if s.render.aovs.is_empty() {return Ok(None);}
        let [iw,ih]=internal;
        let [w,h]=size;
        // AovResolve: size, inner, count, plane, reserved.
        let values_of=[w,h,iw,ih,s.render.aovs.len() as u32,base,0,0];
        let parameters=crate::gpu_memory::buffer(&r.device,&wgpu::BufferDescriptor{label:Some("AOV resolve parameters"),size:std::mem::size_of_val(&values_of) as u64,usage:wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        r.queue.write_buffer(&parameters,0,bytemuck::cast_slice(&values_of));
        let pipeline = r.pipelines.aov_resolve.get_or_init(|| {
            let shader = &native::AOV_RESOLVE_AOV_ACCUMULATE;
            let group = r.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("AOV resolve"), entries: &layout_entries(),
            });
            let layout = r.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("AOV resolve"), bind_group_layouts: &[Some(&group)], immediate_size: 0,
            });
            r.compiler.compute_entry(&layout, &native::shader_module(&r.device, shader), shader.entry, "AOV resolve")
        }).clone();
        let group = pipeline.get_bind_group_layout(0);
        let entries=[entry(0,uniform.as_entire_binding()),entry(1,pixels.as_entire_binding()),entry(2,values.as_entire_binding()),entry(3,parameters.as_entire_binding())];
        let bind=r.device.create_bind_group(&wgpu::BindGroupDescriptor{label:Some("AOV resolve"),layout:&group,entries:&entries});
        Ok(Some(Self{pipeline,bind,size}))
    }
    pub(crate) fn encode(&self,encoder:&mut wgpu::CommandEncoder) {
        let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("AOV sample accumulation"),timestamp_writes:None});
        pass.set_pipeline(&self.pipeline);pass.set_bind_group(0,&self.bind,&[]);pass.dispatch_workgroups(self.size[0].div_ceil(8),self.size[1].div_ceil(8),1);
    }
}

pub(crate) fn layout_entries() -> [wgpu::BindGroupLayoutEntry; 4] {
    use wgpu::BufferBindingType::{Storage, Uniform};
    let types = [Uniform, Storage { read_only: false }, Storage { read_only: true }, Uniform];
    std::array::from_fn(|binding| pipelines::buffer_entry(binding as u32, wgpu::ShaderStages::COMPUTE, types[binding]))
}

/// Admit the scene's interleaved float4 AOV storage before compiling its shaders.
/// Resolved values and packed output planes both use the authored resolution.
pub(crate) fn check_storage(limits: &wgpu::Limits, render: &vork_scene::v2::Render) -> Result<()> {
    let count = render.aovs.len() as u64;
    if count == 0 { return Ok(()); }
    for (name, [w, h]) in [
        ("AOV resolved", render.resolution),
        ("AOV output planes", render.resolution),
    ] {
        // The packed frame also retains its built-in planes. Float readback
        // checks its larger prefix when the caller selects that view precision.
        let prefix = if name == "AOV output planes" {u64::from(crate::constants::PACKED_OUTPUT_PLANES)*4} else {0};
        let bytes = count.checked_mul(16).and_then(|n| n.checked_add(prefix)).and_then(|n| n.checked_mul(u64::from(w))).and_then(|n| n.checked_mul(u64::from(h)));
        anyhow::ensure!(bytes.is_some_and(|bytes| bytes <= limits.max_storage_buffer_binding_size && bytes <= limits.max_buffer_size),
            crate::gpu_memory::device_limit(format_args!("render.aovs: {count} declared; {name}"), format_args!("{} bytes at {w}x{h}",bytes.map_or_else(|| "more than u64::MAX".to_owned(), |n| n.to_string())), format_args!("max_storage_buffer_binding_size={} bytes, max_buffer_size is {} bytes",limits.max_storage_buffer_binding_size,limits.max_buffer_size), "reduce resolution or the number of render.aovs"));
    }
    Ok(())
}

#[cfg(all(test, vork_private_tests))]
include!("aov_tests_private.rs");

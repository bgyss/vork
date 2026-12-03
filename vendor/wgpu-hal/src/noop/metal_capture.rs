//! Opt-in capture of the Slang MSL installed on the no-op backend.

use alloc::{
    format,
    string::{String, ToString as _},
    vec::Vec,
};
use core::sync::atomic::{AtomicUsize, Ordering};
use std::{io, path::PathBuf, sync::OnceLock};

use crate::metal_shader::{place_binding, place_immediates, specialize_argument_arrays};
use wgt::ShaderStages;

const STAGES: [ShaderStages; 5] = [
    ShaderStages::VERTEX,
    ShaderStages::FRAGMENT,
    ShaderStages::COMPUTE,
    ShaderStages::TASK,
    ShaderStages::MESH,
];

#[derive(Debug)]
pub struct BindGroupLayout(Vec<wgt::BindGroupLayoutEntry>);

#[derive(Debug)]
pub struct PipelineLayout([Vec<(u32, u32)>; STAGES.len()]);

#[derive(Debug)]
pub struct ShaderModule(Option<(String, String)>);

crate::impl_dyn_resource!(BindGroupLayout, PipelineLayout, ShaderModule);
impl crate::DynBindGroupLayout for BindGroupLayout {}
impl crate::DynPipelineLayout for PipelineLayout {}
impl crate::DynShaderModule for ShaderModule {}

fn directory() -> Option<&'static PathBuf> {
    static DIRECTORY: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIRECTORY
        .get_or_init(|| std::env::var_os("VORK_MACCI_CAPTURE_DIR").map(PathBuf::from))
        .as_ref()
}

impl BindGroupLayout {
    pub(super) fn new(desc: &crate::BindGroupLayoutDescriptor) -> Self {
        Self(directory().map_or_else(Vec::new, |_| desc.entries.to_vec()))
    }
}

impl PipelineLayout {
    pub(super) fn new(desc: &crate::PipelineLayoutDescriptor<BindGroupLayout>) -> Self {
        Self(STAGES.map(|stage| {
            let mut arrays = Vec::new();
            let mut buffers = 0;
            place_immediates(desc.immediate_size, &mut buffers);
            for group in desc.bind_group_layouts.iter().flatten() {
                for entry in &group.0 {
                    let _ = place_binding(entry, stage, &mut buffers, &mut arrays);
                }
            }
            arrays
        }))
    }

    pub(super) fn capture(
        &self,
        stage: &crate::ProgrammableStage<ShaderModule>,
        visibility: ShaderStages,
        pipeline: crate::Label<'_>,
    ) -> Result<(), crate::PipelineError> {
        if let Some((label, source)) = &stage.module.0 {
            let index = STAGES
                .iter()
                .position(|&stage| stage == visibility)
                .unwrap();
            let source = specialize_argument_arrays(source, &self.0[index]).map_err(|error| {
                crate::PipelineError::Linkage(visibility, format!("{label}: {error}"))
            })?;
            write_source(
                &source,
                label,
                pipeline.unwrap_or_default(),
                stage.entry_point,
            )
            .map_err(|error| crate::PipelineError::Linkage(visibility, error.to_string()))?;
        }
        Ok(())
    }
}

impl ShaderModule {
    pub(super) fn new(
        desc: &crate::ShaderModuleDescriptor,
        shader: crate::ShaderInput,
    ) -> Result<Self, crate::ShaderError> {
        if let (Some(_), crate::ShaderInput::Msl { shader: source, .. }) = (directory(), shader) {
            let label = desc.label.unwrap_or_default();
            if source.trim().is_empty() {
                return Err(crate::ShaderError::Compilation(format!(
                    "empty Metal module: {label}"
                )));
            }
            if source.contains("[];") {
                return Ok(Self(Some((label.into(), source.into()))));
            }
            write_source(source, label, "", "")
                .map_err(|error| crate::ShaderError::Compilation(error.to_string()))?;
        }
        Ok(Self(None))
    }
}

fn write_source(source: &str, label: &str, pipeline: &str, entry: &str) -> io::Result<()> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = directory()
        .unwrap()
        .join(NEXT.fetch_add(1, Ordering::Relaxed).to_string());
    std::fs::write(path.with_extension("metal"), source)?;
    std::fs::write(
        path.with_extension("identity"),
        [label, pipeline, entry].join("\0"),
    )
}

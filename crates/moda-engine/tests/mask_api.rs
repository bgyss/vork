use moda_engine::{
    device::SampleCounts,
    effects::{mask::MaskPrograms, MaskAtlas, MaskCache, SurfaceViews},
    scratch::ScratchPool,
    seams::MaskPlan,
};

#[test]
fn downstream_callers_can_construct_masks_with_negotiated_counts() {
    let _: fn(
        &wgpu::Device,
        &wgpu::Queue,
        Option<&moda_shaders::WorkingColor>,
        SampleCounts,
    ) -> anyhow::Result<MaskCache> = MaskCache::new;

    let _: fn(
        &wgpu::Device,
        &wgpu::Queue,
        &mut wgpu::CommandEncoder,
        &wgpu::BindGroupLayout,
        &[MaskPlan],
        f64,
        &SurfaceViews,
        &ScratchPool,
        &MaskPrograms,
        Option<&moda_shaders::WorkingColor>,
        SampleCounts,
    ) -> anyhow::Result<MaskAtlas> = MaskAtlas::build;
}

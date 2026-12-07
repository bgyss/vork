//! Packed proposal for one published emission field. Dense and sparse field
//! producers provide the same (tile address, emission bound) pairs. A tile is
//! a rectangular block of cells; edge tiles can have smaller physical volume.

use anyhow::{Result, ensure};

pub(crate) fn tile_width(dims: [u32; 3]) -> u32 {
    dims.into_iter().max().unwrap().div_ceil(8).max(1)
}

pub(crate) struct EmissionTile {
    pub address: u32,
    pub cells: u32,
    pub bound: f32,
}

/// GPU records in address order for both inverse-CDF and point-PDF lookup.
/// The CDF endpoints are the authoritative probabilities (also after rounding).
pub(crate) fn tile_distribution(
    tiles: impl IntoIterator<Item = EmissionTile>,
) -> Result<Vec<[u32; 2]>> {
    let mut sums = Vec::new();
    let mut total = 0.0;
    for tile in tiles {
        ensure!(
            tile.bound.is_finite() && tile.bound >= 0.0 && tile.cells > 0,
            "invalid emission bound or empty volume tile"
        );
        if tile.bound == 0.0 {
            continue;
        }
        ensure!(
            sums.last()
                .is_none_or(|&(address, _)| address < tile.address),
            "emitting tiles must have unique, ascending addresses"
        );
        // All cells in the volume share a world-space Jacobian. It cancels
        // during normalization and is applied when converting the PDF to m^-3.
        total += f64::from(tile.bound) * f64::from(tile.cells);
        sums.push((tile.address, total));
    }
    Ok(sums
        .into_iter()
        .map(|(address, sum)| [address, ((sum / total) as f32).to_bits()])
        .collect())
}

/// Visit a dense publication in tile address order. The producer receives
/// its address and half-open cell range, in local grid coordinates.
pub(crate) fn dense_tile_distribution(
    dims: [u32; 3],
    width: u32,
    mut bound: impl FnMut(u32, [u32; 3], [u32; 3]) -> Result<f32>,
) -> Result<Vec<[u32; 2]>> {
    ensure!(
        width > 0 && dims.iter().all(|&n| n > 0),
        "invalid dense emission grid dimensions"
    );
    let counts = dims.map(|n| n.div_ceil(width));
    let tile_count = counts
        .into_iter()
        .try_fold(1u32, u32::checked_mul)
        .ok_or_else(|| anyhow::anyhow!("volume emission tile count overflow"))?;
    let mut tiles = Vec::with_capacity(tile_count as usize);
    for address in 0..tile_count {
        let origin = [
            address % counts[0],
            address / counts[0] % counts[1],
            address / counts[0] / counts[1],
        ]
        .map(|n| n * width);
        let end: [u32; 3] = std::array::from_fn(|i| origin[i].saturating_add(width).min(dims[i]));
        let extent: [u32; 3] = std::array::from_fn(|i| end[i] - origin[i]);
        let cells = extent
            .into_iter()
            .try_fold(1u32, u32::checked_mul)
            .ok_or_else(|| anyhow::anyhow!("volume emission tile size overflow"))?;
        tiles.push(EmissionTile {
            address,
            cells,
            bound: bound(address, origin, end)?,
        });
    }
    tile_distribution(tiles)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires pinned Slang and a GPU"]
    fn proposal_pdf_matches_replay_in_scaled_world_space() -> Result<()> {
        use crate::{Renderer, medium, pipelines};
        let r = Renderer::new()?;
        let kernel = r#"
import volume_emission;
[[vk::binding(0,0)]] RWStructuredBuffer<float4> result;
export uint medium_word(uint index) {
    // Five cells in X, two occupied tiles, with a partial tile at the boundary.
    uint data[9]={2u,5u,1u,1u,2u,0u,asuint(.25),2u,asuint(1.)};
    return data[index];
}
[shader("compute")][numthreads(64,1,1)] void numerical_test(uint3 id:SV_DispatchThreadID) {
    let p=volume_emission_proposal(0u);
    let cell=emission_cell_volume(p.grid_cells,float3x3(2.,0.,0.,0.,3.,0.,0.,0.,4.));
    float3 point;
    let pdf=p.sample((float(id.x)+.5)/64.,float3(.375,.5,.5),cell,point);
    let chord=emission_chord(float3(0.),float3(.5,0.,0.),10.);
    result[id.x]=float4(point.x,pdf,p.pdf(point,cell),chord);
}
"#;
        let entries = [pipelines::buffer_entry(
            0,
            wgpu::ShaderStages::COMPUTE,
            wgpu::BufferBindingType::Storage { read_only: false },
        )];
        let pipeline =
            medium::test_pipeline(&r, kernel, &medium::Native::default(), &entries, (64, 1, 1))?;
        let output = r.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 64 * 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let bind = r.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: output.as_entire_binding(),
            }],
        });
        let mut encoder = r.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        r.queue.submit([encoder.finish()]);
        let data = crate::emitter_weights::tests::read(&r, &output)?;
        for (i, sample) in data.chunks_exact(4).enumerate() {
            let mass_per_cell = if i < 16 { 0.25 / 2. } else { 0.75 };
            assert_eq!(sample[0] < 2., i < 16);
            assert!((sample[1] - mass_per_cell / (8. * 24. / 5.)).abs() < 1e-7);
            assert_eq!(sample[1], sample[2]);
            assert_eq!(sample[3], 4.);
        }
        Ok(())
    }
    #[test]
    fn partial_edge_tile_has_smaller_volume() -> Result<()> {
        let cdf = dense_tile_distribution([5, 1, 1], 2, |_, lo, _| {
            Ok(if lo[0] >= 2 { 1. } else { 0. })
        })?;
        assert_eq!(cdf, [[1, (2f32 / 3.).to_bits()], [2, 1f32.to_bits()]]);
        Ok(())
    }
    #[test]
    fn edge_tile_mass_and_reverse_probability_agree() -> Result<()> {
        let tile = |address, cells, bound| EmissionTile {
            address,
            cells,
            bound,
        };
        let entries = tile_distribution([tile(0, 8, 1.), tile(1, 8, 0.), tile(2, 2, 4.)])?;
        assert_eq!(entries, [[0, 0.5f32.to_bits()], [2, 1f32.to_bits()]]);
        assert!(tile_distribution([tile(0, 4, 0.)])?.is_empty());
        Ok(())
    }
}

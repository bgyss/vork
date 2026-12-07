// One generation's emission proposal. Sorted tile addresses need not be
// contiguous, so the same lookups work with dense and sparse field storage.
import vork_medium_point;

// Each bisection at least halves a nonempty uint interval. Even a proposal
// with UINT_MAX records converges within 32 steps.
static const uint emission_search_steps = 32u;

public struct VolumeEmissionProposal {
    public uint records;
    public uint count;
    public uint3 grid_cells;
    public uint tile_width;

    uint address(uint index) { return medium_word(records + 2u * index); }
    float cdf(uint index) { return asfloat(medium_word(records + 2u * index + 1u)); }
    uint3 tile_grid() { return (grid_cells - 1u) / tile_width + 1u; }
    uint3 tile_origin(uint key) {
        let dims = tile_grid();
        return uint3(key % dims.x, (key / dims.x) % dims.y, key / dims.x / dims.y) * tile_width;
    }
    float density(uint index, uint3 extent, float world_cell_volume) {
        let mass = cdf(index) - (index == 0u ? 0. : cdf(index - 1u));
        return mass / (world_cell_volume * float(extent.x) * float(extent.y) * float(extent.z));
    }
    // cell_position is in [0,grid_cells), before the carrier's transform.
    public float sample(float choice, float3 jitter, float world_cell_volume, out float3 cell_position) {
        cell_position = 0.;
        uint lo = 0u, hi = count;
        for (uint step = 0u; step < emission_search_steps; ++step) {
            if (lo == hi) break;
            let mid = lo + (hi - lo) / 2u;
            if (cdf(mid) <= choice) lo = mid + 1u; else hi = mid;
        }
        if (lo == count) return 0.;
        let origin = tile_origin(address(lo));
        let extent = min(grid_cells - origin, uint3(tile_width));
        // The final addition can round to the next tile even for jitter < 1.
        let last = asfloat(asuint(float3(origin + extent)) - 1u);
        cell_position = min(float3(origin) + jitter * float3(extent), last);
        return density(lo, extent, world_cell_volume);
    }
    public float pdf(float3 cell_position, float world_cell_volume) {
        if (any(cell_position < 0.) || any(cell_position >= float3(grid_cells))) return 0.;
        let tile = uint3(cell_position) / tile_width;
        let dims = tile_grid();
        let key = tile.x + dims.x * (tile.y + dims.y * tile.z);
        uint lo = 0u, hi = count;
        for (uint step = 0u; step < emission_search_steps; ++step) {
            if (lo == hi) break;
            let mid = lo + (hi - lo) / 2u;
            if (address(mid) < key) lo = mid + 1u; else hi = mid;
        }
        if (lo == count) return 0.;
        if (address(lo) != key) return 0.;
        let extent = min(grid_cells - tile * tile_width, uint3(tile_width));
        return density(lo, extent, world_cell_volume);
    }
};

// Express a volume-point proposal and the continuation direction in the same
// measure. The auxiliary conditional distance density is uniform on the
// positive ray's chord through this carrier. Its length cancels between the
// coefficient and the effective angular PDF. On a tracked segment it only
// sets the MIS partition; the segment estimator retains its original weight.
public float emission_chord(float3 local_point, float3 local_direction, float distance) {
    float near = -distance;
    float far = 3.402823466e38;
    for (uint axis = 0u; axis < 3u; ++axis) {
        float d = local_direction[axis];
        if (d == 0.) continue;
        float a = (-1. - local_point[axis]) / d;
        float b = (1. - local_point[axis]) / d;
        near = max(near, min(a, b));
        far = min(far, max(a, b));
    }
    return max(0., far - near);
}

public VolumeEmissionProposal volume_emission_proposal(uint header) {
    VolumeEmissionProposal p;
    p.records = header + 5u;
    p.count = medium_word(header);
    p.grid_cells = uint3(medium_word(header + 1u), medium_word(header + 2u), medium_word(header + 3u));
    p.tile_width = medium_word(header + 4u);
    return p;
}

public float emission_cell_volume(uint3 dims, float3x3 local_to_world) {
    return 8. * abs(determinant(local_to_world)) / (float(dims.x) * float(dims.y) * float(dims.z));
}

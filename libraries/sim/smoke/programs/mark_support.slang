#include "sim/sparse/grid.slang"
#define SMOKE_STOCK_LAWS
#include "sim/smoke/sources.slang"
#undef SMOKE_STOCK_LAWS
struct Inputs {
    float radius;
    float3 cell;
    uint inlet;
    uint vent;
};
groupshared float4 tileSignal[64];
void compute(ComputeContext tick, Inputs i) {
    uint key = tick.id.x / 64u;
    uint lane = tick.id.x % 64u;
    uint3 n = support_dims;
    uint3 tile = sparse_tile_coord(key,n);
    float3 low = float3(8u*tile)*i.cell;
    float3 high = float3(min(8u*(tile+1u),shape_load(0)))*i.cell;
    float3 extent = float3(shape_load(0))*i.cell;
    float3 centre = smoke_inlet_centre(extent, i.radius);
    float3 gap = max(max(low-centre,centre-high),0.);
    // Include the inlet's full lateral oscillation and its Gaussian down
    // to exp(-25), before adding transport and pressure padding.
    gap.x = max(0.,gap.x-smoke_inlet_swing*i.radius);
    bool live = i.inlet != 0 && dot(gap.xz/i.radius,gap.xz/i.radius) <= 25.
                              && gap.y/i.radius <= 5.;
    uint row = old_page_load(key);
    float3 speed = 0.;
    // Keep a previously occupied tile until its signals fall below a quarter
    // of the entry thresholds. Halo-only tiles do not inherit occupancy.
    float threshold = tick.dt > 0. && occupied_load(key) != 0u ? .25 : 1.;
    if (row != 0xffffffffu) {
        for (uint offset = lane; offset < 512; offset += 64u) {
            uint3 cell = sparse_cell_coord(key,offset,n);
            uint3 shape = shape_load(0);
            if (any(cell >= shape)) continue;
            uint id = row*512u+offset;
            float3 v = abs(v_load(id));
#ifdef SMOKE_OPEN
            for (int axis=0;axis<3;++axis) {
                if (cell[axis]+1u == shape[axis])
                    v[axis] = max(v[axis],abs(high_load(sparse_exterior_slot(cell,shape,axis))));
            }
#endif
            speed = max(speed,v);
            live = live || d_load(id)>1e-7*threshold || t_load(id)>1e-4*threshold || fuel_load(id)>1e-7*threshold;
        }
        live = live || any(speed > 1e-4*threshold);
    }
    tileSignal[lane] = float4(speed,float(live));
    GroupMemoryBarrierWithGroupSync();
    for (uint stride = 32u; stride > 0u; stride >>= 1u) {
        if (lane < stride) tileSignal[lane] = max(tileSignal[lane],tileSignal[lane + stride]);
        GroupMemoryBarrierWithGroupSync();
    }
    if (lane != 0u) return;
    speed = tileSignal[0].xyz;
    live = tileSignal[0].w > 0.;
    occupied_store(key, uint(live));
    if (!live) return;
    // Both traces, two reconstruction neighbours, and two tiles of pressure air.
    uint3 halo = uint3(min(ceil((speed*tick.dt/i.cell + 2.)/8.) + 2.,float3(n)));
    int3 first = max(int3(tile)-int3(halo),0);
    int3 last = min(int3(tile)+int3(halo),int3(n)-1);
    // A component touching an unobstructed domain face already has a pressure
    // outlet. Keep the ceiling corridor for interior sources and collider rooms.
    if (i.vent == 2u || (i.vent == 1u && all(first > 0) && all(last < int3(n)-1)))
        last.y = int(n.y)-1;
    for (int z=first.z; z<=last.z; ++z)
        for (int y=first.y; y<=last.y; ++y)
            for (int x=first.x; x<=last.x; ++x)
                support_atomic_or(uint(x)+n.x*(uint(y)+n.y*uint(z)),1u);
}

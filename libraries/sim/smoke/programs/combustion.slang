#ifndef SMOKE_RESOLUTION
#define SMOKE_RESOLUTION(dims) dims
#endif
#define SMOKE_STOCK_LAWS
#include "sim/smoke/sources.slang"

struct Inputs {
    float3 cell = float3(1.);
    float3 origin = float3(0.);
    float radius;
    float cooling_rate;
    float3 rate;
    float burn_rate;
    float expansion = 0.;
    float soot_yield = 0.35;
};
void compute(ComputeContext ctx, Inputs inputs) {
    uint id = ctx.id.x;
    uint3 dims = SMOKE_RESOLUTION(d1_dims);
#ifdef SMOKE_SPARSE
    uint3 p = sparse_cell_coord(keys_load(id >> 9),id & 511u,page_dims);
#else
    uint3 p = uint3(id % dims.x, (id / dims.x) % dims.y, id / (dims.x * dims.y));
#endif
    float3 local = (float3(p) + .5) * inputs.cell;
    float3 extent = inputs.cell * float3(dims);
#ifdef SMOKE_ACCUMULATED_RATES
    float3 rate = rates_load(id);
#else
    float3 rate = stock_smoke_inlet_world(local, extent, ctx.time, inputs.radius, inputs.rate);
#endif
    float3 incoming = float3(d1_load(id), t1_load(id), fuel1_load(id));
    float4 result = stock_smoke_reaction(incoming, rate, ctx.dt, inputs.cooling_rate,
                                         inputs.burn_rate, inputs.soot_yield, local / extent);
    float dilution = exp(-inputs.expansion * result.w * ctx.dt);
    d_store(id, result.x * dilution);
    t_store(id, result.y);
    fuel_store(id, result.z * dilution);
    flame_store(id, result.w);
}

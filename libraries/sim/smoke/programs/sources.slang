#define SMOKE_STOCK_LAWS
#include "sim/smoke/sources.slang"
#undef SMOKE_STOCK_LAWS
struct Inputs {float3 cell=float3(1.); float3 origin=float3(0.);  float radius; float cooling_rate; float3 rate; float burn_rate; float soot_yield = 0.35;};
float3 smoke_source(float3 p,float time,float dt,float3 q,Inputs inputs) {
    float3 local = p-inputs.origin;
    float3 extent = inputs.cell*float3(d1_dims);
    float3 rate = stock_smoke_inlet_world(local, extent, time, inputs.radius, inputs.rate);
    return stock_smoke_reaction(q, rate, dt, inputs.cooling_rate, inputs.burn_rate, inputs.soot_yield, local/extent).xyz;
}
struct SmokeDomain {
    int3 SMOKE_DIMS;
    float3 SMOKE_CELL;
    float3 SMOKE_ORIGIN;
#include "sim/smoke/sources.slang"
};
void compute(ComputeContext ctx, Inputs i) {
    SmokeDomain domain = {int3(d1_dims), i.cell, i.origin};
    domain.smoke_sources(ctx, i);
}

#ifndef SMOKE_RESOLUTION
#define SMOKE_RESOLUTION(dims) dims
#endif
struct Inputs {float expansion=0.; float3 cell=float3(1.); float3 origin=float3(0.); };
struct SmokeDomain {
    int3 SMOKE_DIMS;
    float3 SMOKE_CELL;
    float3 SMOKE_ORIGIN;
#ifdef SMOKE_OPEN
    float expansion;
#endif
#include "sim/smoke/divergence.slang"
};
void compute(ComputeContext ctx,Inputs i) { SmokeDomain domain = {int3(SMOKE_RESOLUTION(v2_dims)), i.cell, i.origin
#ifdef SMOKE_OPEN
    , i.expansion
#endif
    }; domain.smoke_divergence(ctx);}

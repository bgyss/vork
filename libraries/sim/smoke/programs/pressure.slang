#ifndef SMOKE_RESOLUTION
#define SMOKE_RESOLUTION(dims) dims
#endif
struct Inputs {float3 cell=float3(1.); float3 origin=float3(0.);  int colour=0; float relaxation=1.5;};
struct SmokeDomain {
    int3 SMOKE_DIMS;
    float3 SMOKE_CELL;
    float3 SMOKE_ORIGIN;
#include "sim/smoke/pressure.slang"
};
void compute(ComputeContext ctx,Inputs i) { SmokeDomain domain = {int3(SMOKE_RESOLUTION(rhs_dims)), i.cell, i.origin}; domain.smoke_pressure(ctx,i.colour,i.relaxation);}

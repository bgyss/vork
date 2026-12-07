#ifndef SMOKE_RESOLUTION
#define SMOKE_RESOLUTION(dims) dims
#endif
#if defined(SMOKE_WARN_OPEN_FLOOR) && !defined(SMOKE_ACCUMULATED_RATES)
#define SMOKE_WARN_STOCK_INLET
#define SMOKE_STOCK_LAWS
#include "sim/smoke/sources.slang"
#endif
struct Inputs {
    float3 cell=float3(1.);
    float3 origin=float3(0.);
#ifdef SMOKE_WARN_STOCK_INLET
    float radius;
    float3 rate;
#endif
};
struct SmokeDomain {
    int3 SMOKE_DIMS;
    float3 SMOKE_CELL;
    float3 SMOKE_ORIGIN;
#ifdef SMOKE_WARN_STOCK_INLET
    float radius;
    float3 rate;
#endif
#include "sim/smoke/project.slang"
};
void compute(ComputeContext ctx,Inputs i) {
    SmokeDomain domain = {int3(SMOKE_RESOLUTION(v2_dims)), i.cell, i.origin
#ifdef SMOKE_WARN_STOCK_INLET
        , i.radius, i.rate
#endif
    };
    domain.smoke_project(ctx);
}

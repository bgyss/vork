#ifndef SMOKE_RESOLUTION
#define SMOKE_RESOLUTION(dims) dims
#endif
struct Inputs {float3 cell=float3(1.); float3 origin=float3(0.);  float radius; float turbulence; float buoyancy;};
float3 smoke_force(float3 p,float time,float3 q,Inputs inputs) {
    float3 f=float3(sin(p.z/inputs.radius+time),0.,cos(p.x/inputs.radius-time))*inputs.turbulence*saturate(q.x+q.y/1000.);
    f.y=inputs.buoyancy*q.y-.1*q.x;
    return f;
}
struct SmokeDomain {
    int3 SMOKE_DIMS;
    float3 SMOKE_CELL;
    float3 SMOKE_ORIGIN;
#include "sim/smoke/forces.slang"
};
void compute(ComputeContext ctx,Inputs i) { SmokeDomain domain = {int3(SMOKE_RESOLUTION(d_dims)), i.cell, i.origin}; domain.smoke_forces(ctx,i);}

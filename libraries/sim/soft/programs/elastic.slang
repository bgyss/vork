struct Inputs {uint first; float dampingTime;};
#include "sim/soft/rate.slang"
#include "sim/soft/volume.slang"
void compute(ComputeContext ctx,Inputs inputs){
    float h = ctx.dt * step_fraction_load(0);
    if (h == 0) return;
    uint k=elastic_order_load(inputs.first+ctx.id.x);
    soft_project_tet(k,h,inputs.dampingTime,true);soft_project_tet(k,h,inputs.dampingTime,false);
}

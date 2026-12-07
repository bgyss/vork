struct Inputs {uint first; float rate;};
#include "sim/soft/rate.slang"
#include "sim/soft/membrane.slang"
void compute(ComputeContext ctx,Inputs inputs){
    uint k=strain_order_load(inputs.first+ctx.id.x);
    soft_project_membrane(k,ctx.dt,inputs.rate);
}

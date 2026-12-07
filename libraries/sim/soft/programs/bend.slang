struct Inputs {uint first; float rate;};
#include "sim/soft/rate.slang"
#define SOFT_RATE_DAMPING 1
#include "sim/soft/hinge.slang"
void compute(ComputeContext ctx,Inputs inputs){
    uint k=bend_order_load(inputs.first+ctx.id.x);
    cloth_bend(k,ctx.dt,inputs.rate);
}

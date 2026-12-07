struct Inputs { float staticFriction; float dynamicFriction; };
#include "sim/soft/contact_constraint.slang"
void compute(ComputeContext ctx, Inputs inputs) {
    if (step_fraction_load(0)!=0)
        soft_solve_contact(ctx.id.x,inputs.staticFriction,inputs.dynamicFriction);
}

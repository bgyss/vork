struct Inputs {
    Geometry collider;
    float contactOffset;
    float restOffset;
};
#include "sim/soft/contact.slang"
void compute(ComputeContext ctx, Inputs inputs) {
    if (step_fraction_load(0) == 0) return;
    soft_contact(ctx.id.x,inputs);
}

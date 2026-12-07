struct Inputs {};
void compute(ComputeContext ctx, Inputs inputs) {
    uint i = ctx.id.x;
    tick_p_store(i, p_load(i));
    tick_v_store(i, velocity_load(i));
}

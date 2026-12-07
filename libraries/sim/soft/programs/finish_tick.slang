struct Inputs {};
void compute(ComputeContext ctx, Inputs inputs) {
    uint4 clock = step_clock_load(0);
    if (clock.x == 0) return;
    uint i = ctx.id.x;
    p_store(i, tick_p_load(i));
    velocity_store(i, tick_v_load(i));
    // A bounded repeat can finish before the tick even if every attempted
    // substep was valid. A restored tick must always publish a failure.
    if (i == 0) inversion_store(0, max(1u, clock.z));
}

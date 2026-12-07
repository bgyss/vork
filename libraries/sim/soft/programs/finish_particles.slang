struct Inputs { uint lastBatch; };
void compute(ComputeContext ctx, Inputs inputs) {
    float h = ctx.dt * step_fraction_load(0);
    if (h == 0) return;
    uint i = ctx.id.x;
    if (attempt_error_load(0) != 0) {
        p_store(i, old_load(i));
    } else if (batches_load(0) == inputs.lastBatch) {
        velocity_store(i, (p_load(i)-old_load(i)-split_shift_load(i))/h);
    }
}

struct Inputs { uint lastBatch; };
void compute(ComputeContext ctx, Inputs inputs) {
    if (step_fraction_load(0) == 0) return;
    uint4 clock = step_clock_load(0);
    uint error = attempt_error_load(0);
    uint batch = batches_load(0);
    if (error == 0 && batch < inputs.lastBatch) {
        batches_store(0,batch+1);
        return;
    }
    batches_store(0,0);
    if (error != 0) {
        clock.z = error;
        clock.y >>= 1;
    } else {
        clock.x -= clock.y;
        clock.y = min(clock.x, clock.y*2);
    }
    step_clock_store(0, clock);
    attempt_error_store(0, 0);
    step_fraction_store(0, float(clock.y) / float(clock.w));
    step_done_store(0, clock.y == 0 ? 1u : 0u);
}

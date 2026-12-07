// Use exactly representable binary fractions of the scene interval. Clock
// components are remaining units, attempted units, last failed tet+1, units per nominal tick.
struct Inputs {};
void compute(ComputeContext ctx, Inputs inputs) {
    batches_store(0,0);
    const uint units = 1u << 23;
    step_clock_store(0, uint4(units, units, 0, units));
    attempt_error_store(0, 0);
    step_fraction_store(0, 1);
    step_done_store(0, 0);
}

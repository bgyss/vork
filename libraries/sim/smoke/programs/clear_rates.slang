struct Inputs {}
void compute(ComputeContext tick, Inputs inputs) {
    rates_store(tick.id.x, float3(0.));
}

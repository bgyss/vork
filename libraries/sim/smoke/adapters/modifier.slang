void compute(ComputeContext tick, Inputs inputs) {
    let selected : functype(Cell, SmokeRate, Inputs) -> SmokeValues = modifier;
    SmokeDomain grid = smoke_domain();
    uint id = tick.id.x;
    int3 p = grid.smoke_cell(id);
    float3 q = grid.quantities(p);
    float3 sum = rates_load(id);
    SmokeRate rate = {sum.x, sum.y, sum.z};
    SmokeValues result = modifier(grid.context(float3(p), q, tick), rate, inputs);
    float3 next = float3(result.density, result.temperature, result.fuel);
    bool3 invalid = !smoke_finite(next) | (next < 0.);
    if (any(invalid)) smoke_invalid(tick.frame, grid.logical_cell(p), invalid);
    else
        q = next;
    density_store(id, q.x);
    temperature_store(id, q.y);
    out_fuel_store(id, q.z);
}

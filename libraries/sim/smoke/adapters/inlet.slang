import sim;
#define SMOKE_STOCK_LAWS
#include "sim/smoke/sources.slang"
#undef SMOKE_STOCK_LAWS


public struct Inputs {
    public float radius;
    public float3 rate;
};

public SmokeRate source(Cell c, Inputs i) {
    float3 q = stock_smoke_inlet_world(c.position-c.origin, c.cell_size*float3(c.dims),
        c.time, i.radius, i.rate);
    return {q.x, q.y, q.z};
}

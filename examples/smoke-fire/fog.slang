import sim;

public struct Inputs {
    public float radius;
    public float3 rate;
};

public SmokeRate source(Cell c, Inputs i) {
    // Charge a shallow bank, then let it drift.
    if (c.time >= 1. / 6.) return {0., 0., 0.};
    float3 p = c.position - c.origin;
    float2 centered = p.xz - .5 * float2(c.dims.x, c.dims.z) * c.cell_size.xz;
    float2 q = centered / (1.44 * i.radius);
    float2 edge = saturate(1. - q*q*q*q);
    float layer = exp(-p.y / .5) * (.7 + .3 * sin(2. * centered.x + .8 * sin(3. * centered.y)));
    return {i.rate.x * layer * edge.x * edge.y, 0., 0.};
}

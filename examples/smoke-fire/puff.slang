import sim;

public struct Inputs {
    public float radius;
    public float3 rate;
};

public SmokeRate source(Cell c, Inputs i) {
    // A brief, lobed burst centered 1.4 metres above the floor.
    if (c.time >= 0.1) return {0., 0., 0.};
    float3 p = c.position - c.origin - float3(0.5 * c.dims.x * c.cell_size.x,
        1.4, 0.5 * c.dims.z * c.cell_size.z);
    float lobes = 1. + .13 * sin(7. * p.x) * sin(6. * p.y) * cos(8. * p.z);
    float shape = saturate(1. - length(p) / (i.radius * lobes));
    return {i.rate.x * shape, i.rate.y * pow(shape, .35), 0.};
}

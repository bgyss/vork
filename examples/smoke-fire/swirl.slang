import sim;

public struct Inputs {
    public float radius;
    public float strength;
    public float buoyancy;
};

public float3 force(Cell c, Inputs i) {
    float weight = saturate(c.density + c.temperature / 1000.);
    float x = sin(c.position.z / i.radius + c.time);
    float z = cos(c.position.x / i.radius - c.time);
    return float3(x * i.strength * weight, i.buoyancy * c.temperature - .1 * c.density, z * i.strength * weight);
}

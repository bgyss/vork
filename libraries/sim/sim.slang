module sim;

public struct Cell {
    public float3 position;
    public float3 velocity;
    public float time;
    public float dt;
    public float density;
    public float temperature;
    public float fuel;
    public float3 origin;
    public float3 cell_size;
    public uint3 dims;
}

public struct SmokeRate {
    public float density;
    public float temperature;
    public float fuel;
}

public struct SmokeValues {
    public float density;
    public float temperature;
    public float fuel;
}

public struct Point {
    public float3 position;
    public float3 velocity;
    public uint id;
    public float time;
    public float dt;
}

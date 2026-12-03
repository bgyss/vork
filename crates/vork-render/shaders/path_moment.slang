import vork_sampling;
public struct PathMoment {
    public float4 mean;
    public float4 variance;
    public uint count;
    public float rgb_noise;
    public float alpha_noise;
    public float required;
};
public uint path_pilot_count(uint cap) {return max(16u,uint(sqrt(float(cap))));}

public bool path_monitor(uint2 p) { return (p.x & 3u) == ((p.y >> 2u) & 1u) && (p.y & 3u) == 1u; }

// Only the opposite checkerboard's pilots and unconditional monitors set required.
public bool path_admitted(uint2 xy, uint count, float required, uint cap) {
    return count < path_pilot_count(cap) || path_monitor(xy) || float(count) < required;
}

public static const float calibration_threshold = 0.01;

public float path_required_samples(float deviation, float calibrated, float coverage, uint cap, float threshold) {
    let allowance = calibrated > 0. ? calibrated * (threshold / calibration_threshold) : 0.;
    let fraction = deviation > 0. ? 1. / (1. + allowance / deviation) : 0.;
    let pilot = path_pilot_count(cap);
    let coverage_required = coverage > 0. ? min(float(cap), coverage / (threshold * threshold)) : 0.;
    return max(float(pilot) + float(cap - pilot) * fraction * fraction, coverage_required);
}

public uint path_seed_frame(uint sampling_flags, uint nominal_frame) {
    return (sampling_flags & 4u) != 0u ? nominal_frame : 0u;
}

public uint calibration_pair(uint2 stratum, uint2 size, uint seed, uint frame_index) {
    let jitter = screen_ray_hash(stratum, seed, frame_index);
    let p = ((stratum * 256u + uint2(jitter & 255u, (jitter >> 8u) & 255u)) * size) / 8192u;
    // Pair within a row (or vertically for a one-column image).
    let coordinate = size.x > 1u ? p.x : p.y;
    let extent = size.x > 1u ? size.x : size.y;
    return p.y * size.x + p.x - coordinate + min(coordinate & ~1u, extent - 2u);
}

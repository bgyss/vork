import path_moment;
import vork_prelude;
[[vk::binding(2,0)]] ConstantBuffer<Frame> frame : register(b2);
[[vk::binding(0,0)]] RWStructuredBuffer<PathMoment> moments : register(u0);
struct AdaptiveConfig {
    uint2 size;
    uint cap;
    float threshold;
    uint pilot;
    uint seed;
    uint sampling_flags;
};
[[vk::binding(1,0)]] ConstantBuffer<AdaptiveConfig> config : register(b1);

// Calibrate each checkerboard from 32 x 32 strata of the independent pilot.
static const float contrast_deviation = 0.5;
// The bounded pilot allowance is calibrated for one percent display noise.

groupshared float2 power_sum[64];
void calibrate(uint lane) {
    let pixels = config.size.x * config.size.y;
    float2 sum = 0.;
    if (pixels >= 2u) {
        for (uint i = lane; i < 1024u; i += 64u) {
            let stratum = uint2(i % 32u, i / 32u);
            let first = calibration_pair(stratum, config.size, config.seed, path_seed_frame(config.sampling_flags, asuint(frame.scene.y)));
            let phase = (first / config.size.x + first % config.size.x) & 1u;
            // Bound each observation before pooling: even an arbitrarily
            // bright emitter can contribute at most the share of strata that sample it.
            let ceiling = contrast_deviation * contrast_deviation;
            sum[phase] += min(abs(moments[first].rgb_noise), ceiling);
            sum[1u - phase] += min(abs(moments[first + 1u].rgb_noise), ceiling);
        }
    }
    power_sum[lane] = sum;
    GroupMemoryBarrierWithGroupSync();
    for (uint step = 32u; step > 0u; step >>= 1u) {
        if (lane < step) power_sum[lane] += power_sum[lane + step];
        GroupMemoryBarrierWithGroupSync();
    }
    if (lane == 0u) moments[pixels].variance.xy = power_sum[0] / (1024. * contrast_deviation);
}

groupshared int quiet_balance[2];
groupshared uint sparse_phases;

// Within a 24x24 region, each checkerboard contributes up to 288 pilots.
// Check for quiet peers alongside a poorly observed tail before any peer can
// retire. Keep that decision through later checks, including after monitors
// accumulate enough samples that the original tail no longer stands out.
void test_support(uint2 xy, uint lane) {
    if (lane < 2u) quiet_balance[lane] = 0;
    if (lane == 0u) sparse_phases = 0u;
    GroupMemoryBarrierWithGroupSync();
    let phase = (xy.x + xy.y) & 1u;
    let threshold_sq = config.threshold * config.threshold;
    // Keep the quiet-peer classification stable when a profile asks for less error.
    let quiet_power = float(path_pilot_count(config.cap)) * (calibration_threshold * calibration_threshold);
    let cap_power = float(config.cap) * threshold_sq;
    int balance = 0;
    bool tail = false;
    for (int dy = -8; dy <= 8; dy += 8) {
        for (int dx = -8; dx <= 8; dx += 8) {
            let p = int2(xy) + int2(dx, dy);
            if (any(p < 0) || any(p >= int2(config.size))) continue;
            let power = moments[uint(p.y) * config.size.x + uint(p.x)].rgb_noise;
            balance += abs(power) <= quiet_power ? 1 : -1;
            tail = tail || power < -cap_power;
        }
    }
    InterlockedAdd(quiet_balance[phase], balance);
    if (tail) InterlockedOr(sparse_phases, 1u << phase);
    GroupMemoryBarrierWithGroupSync();
    if (any(xy >= config.size)) return;
    let opposite = 1u - phase;
    let sparse = (sparse_phases & (1u << opposite)) != 0u && quiet_balance[opposite] >= 0;
    let pixel = xy.y * config.size.x + xy.x;
    if (path_monitor(xy)) {
        // A perfectly quiet pilot cannot estimate the rate of a later event.
        let monitor = moments[pixel];
        moments[pixel].required = monitor.rgb_noise == 0. && monitor.alpha_noise == 0. ? -1. : 0.;
    } else {
        moments[pixel].required = sparse ? asfloat(0x7f800000u) : 0.;
    }
}

// Monitors always trace, so their late evidence is independent of both
// checkerboards. Use the same surrounding tiles as the common support check.
groupshared uint late_support;
void recheck_monitors(uint2 xy, uint lane) {
    if (lane == 0u) late_support = 0u;
    GroupMemoryBarrierWithGroupSync();
    if (path_monitor(xy)) {
        bool found = false;
        for (int y = -8; y <= 8; y += 8) {
            for (int x = -8; x <= 8; x += 8) {
                let p = int2(xy) + int2(x,y);
                if (any(p < 0) || any(p >= int2(config.size))) continue;
                let m = moments[uint(p.y) * config.size.x + uint(p.x)];
                found = found || (m.required < 0. && (m.rgb_noise > 0. || m.alpha_noise > 0.));
            }
        }
        if (found) InterlockedOr(late_support, 1u);
    }
    GroupMemoryBarrierWithGroupSync();
}
[shader("compute")][numthreads(8,8,1)]
void reduce(uint3 tid : SV_DispatchThreadID, uint3 group : SV_GroupID, uint lane : SV_GroupIndex) {
    if (config.pilot != 0u) {
        if (all(group.xy == uint2(0))) calibrate(lane);
        test_support(tid.xy, lane);
        return;
    }
    recheck_monitors(tid.xy, lane);
    if (tid.x >= config.size.x || tid.y >= config.size.y) return;
    let pixel = tid.y * config.size.x + tid.x;
    let m = moments[pixel];
    if (path_monitor(tid.xy) || isinf(m.required)) return;
    if (late_support != 0u) {
        moments[pixel].required = asfloat(0x7f800000u);
        return;
    }
    let origin = int2(tid.xy) - 3;
    float rgb = 0.;
    float coverage = 0.;
    uint neighbors = 0u;
    for (int y = 0; y < 8; ++y) {
        for (int x = (y + 1) & 1; x < 8; x += 2) {
            let p = origin + int2(x,y);
            if (any(p < 0) || any(p >= int2(config.size))) continue;
            let peer = moments[uint(p.y) * config.size.x + uint(p.x)];
            rgb += abs(peer.rgb_noise);
            coverage = max(coverage, peer.alpha_noise);
            neighbors++;
        }
    }
    let opposite = (tid.x + tid.y + 1u) & 1u;
    if (neighbors == 0u) {
        moments[pixel].required = float(config.cap);
        return;
    }

    // Allocate the independent follow-up after the common pilot. Its additional
    // error at n follow-up samples is s/sqrt(n) - s/sqrt(cap - pilot).
    // Solve for n using the opposite pilot's bounded error allowance.
    let calibrated = moments[config.size.x * config.size.y].variance[opposite];
    moments[pixel].required = path_required_samples(sqrt(rgb / float(neighbors)), calibrated, coverage, config.cap, config.threshold);
}

struct Inputs { float3 gravity; float interval; };
// CCD receipt fields and numeric failure codes, shared with compute_sim_status.rs.
static const uint degenerate_collider = 2;
static const uint nonfinite_collider_centre = 3;
static const uint nonfinite_velocity = 4;

void compute(ComputeContext tick, Inputs inputs) {
    uint failed_tick = ccd_status_load(RIGID_FAIL_TICK);
    if (failed_tick != 0xffffffff) {
        uint failure = ccd_status_load(RIGID_FAIL_CODE);
        if (failed_tick != tick.frame ||
            failure == degenerate_collider || failure == nonfinite_collider_centre) return;
    }
    uint body = tick.id.x;
    if (inverse_mass_load(body) == 0.) return;
    float3 a = acceleration_load(body);
    bool changed = any(a != last_acceleration_load(body));
    if (changed || asleep_load(body) == 0) {
        float3 v = velocity_load(body) + inputs.interval * (inputs.gravity + a);
        if (any((asuint(v) & 0x7f800000u) == 0x7f800000u)) {
            // Every failing lane participates in reporting the lowest body ID.
            ccd_status_atomic_min(RIGID_FAIL_BODY, body);
            ccd_status_atomic_exchange(RIGID_FAIL_CODE, nonfinite_velocity);
            ccd_status_atomic_exchange(RIGID_FAIL_REQUIRED, 0);
            ccd_status_atomic_compare_exchange(RIGID_FAIL_TICK, 0xffffffff, tick.frame);
            return;
        }
        velocity_store(body, v);
    }
    changed_store(body, changed ? 1 : 0);
    last_acceleration_store(body, a);
}

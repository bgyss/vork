import sim;
import sim_callback;

// Sample the incoming generation once per body. Substeps integrate the
// acceleration over their own intervals, including intervals split by CCD.
void compute(ComputeContext tick, Inputs inputs) {
    let selected : functype(Point, Inputs) -> float3 = force;
    uint body = tick.id.x;
    if (inverse_mass_load(body) == 0.) return;
    Point p = {position_load(body), velocity_load(body), body, tick.time, tick.dt};
    float3 a = force(p, inputs);
    bool3 invalid = (asuint(a) & 0x7f800000u) == 0x7f800000u;
    if (any(invalid)) {
        uint first = status_atomic_compare_exchange(0u, 0xffffffffu, tick.frame);
        if (first == 0xffffffffu || first == tick.frame) {
            for (uint field = 0; field < 3; ++field)
                if (invalid[field]) status_atomic_min(1u + field, body);
        }
        a = 0.;
    }
    acceleration_store(body, a);
}

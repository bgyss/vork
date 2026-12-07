// Contacts and neighbouring colours also move a tet's particles. Validate
// the whole trial before reconstructing any velocities or committing time.
struct Inputs {};
void compute(ComputeContext ctx, Inputs inputs) {
    if (step_fraction_load(0) == 0) return;
    uint i = ctx.id.x;
    uint4 ids = tet_load(i);
    float3 p = p_load(ids.x);
    float det = dot(p_load(ids.y)-p, cross(p_load(ids.z)-p, p_load(ids.w)-p));
    if (!(det > 0) || !isfinite(det)) attempt_error_atomic_max(0, i+1);
}

struct Body {
    float3 centre;
    float3 v;
    float3 w;
    float inverseMass;
    float3 inertiaX;
    float3 inertiaY;
    float3 inertiaZ;
};

Body readBody(PairPose pose, uint id) {
    Body body;
    body.centre = pairCentre(pose, id);
    body.v = velocity_load(id);
    body.w = angular_velocity_load(id);
    body.inverseMass = inverse_mass_load(id);
    body.inertiaX = inverse_inertia_x_load(id);
    body.inertiaY = inverse_inertia_y_load(id);
    body.inertiaZ = inverse_inertia_z_load(id);
    return body;
}

float3 inverseInertia(Body body, float3 torque) {
    return body.inertiaX * torque.x + body.inertiaY * torque.y + body.inertiaZ * torque.z;
}

float3 response(Body body, float3 arm, float3 impulse) {
    return impulse * body.inverseMass + cross(inverseInertia(body, cross(arm, impulse)), arm);
}

void applyImpulse(inout Body body, float3 arm, float3 impulse) {
    body.v += impulse * body.inverseMass;
    body.w += inverseInertia(body, cross(arm, impulse));
}

void writeBody(uint id, Body body) {
    if (body.inverseMass > 0) {
        velocity_store(id, body.v);
        angular_velocity_store(id, body.w);
    }
}

// Coulomb friction at one point with maximal dissipation. Over the disc
// |l| <= limit, minimise the relative kinetic energy of the tangential
// slip: the impulse is l = (K + g I)^-1 K u for the unconstrained impulse
// u and the multiplier g >= 0 that puts it on the disc. The resulting slip
// velocity is then -g l: friction opposes the slip it leaves. A radial clamp
// of u instead turns the impulse away from the slip wherever K couples the
// two tangent directions (a box corner), weakening sliding friction.
float3 coneProject(float3 t, float3 s, float tt, float ts, float ss, float3 unconstrained, float limit) {
    float u1 = dot(t, unconstrained), u2 = dot(s, unconstrained);
    float2 b = float2(tt * u1 + ts * u2, ts * u1 + ss * u2);
    float reach = length(b);
    // |l(g)| <= |b| / g, so the multiplier lies in [0, |b| / limit]. A
    // slip far beyond the cone leaves l along b, which opposes the slip.
    float most = reach / limit;
    float2 l = b;
    if (most < 1e4 * (tt + ss)) {
        // Newton on 1/|l(g)| - 1/limit, which is concave and increasing in
        // g, converges monotonically from g = 0. Three fixed steps put the
        // direction within a fraction of a degree of the root; the rescale
        // below supplies the magnitude. A fixed count with no early exit
        // keeps the driver's compile of this kernel short.
        float gamma = 0.;
        for (uint i = 0; i < 4; ++i) {
            float a = tt + gamma, c = ss + gamma;
            float d = a * c - ts * ts;
            l = float2(c * b.x - ts * b.y, a * b.y - ts * b.x) / d;
            if (i == 3) break;
            float size = length(l);
            float2 e = l / size;
            // e^T (K + g I)^-1 e, positive for the positive definite K.
            float curvature = (c * e.x * e.x - 2. * ts * e.x * e.y + a * e.y * e.y) / d;
            gamma = clamp(gamma + (size / limit - 1.) / curvature, 0., most);
        }
    }
    float size = length(l);
    if (!(size > 0.) || isinf(size)) return unconstrained * (limit / length(unconstrained));
    l *= limit / size;
    return t * l.x + s * l.y;
}

// Returns the largest velocity change this pass made at any of its points.
float solvePair(float tickDuration, uint pair, bool warmStart, bool refine) {
    PairPose pose = samplePairPose(pair_a_load(pair), pair_b_load(pair), tickDuration);
    uint a = pair_a_load(pair), b = pair_b_load(pair);
    if ((inverse_mass_load(a) == 0 || asleep_load(a) != 0)
        && (inverse_mass_load(b) == 0 || asleep_load(b) != 0)) return 0.;
    Body first = readBody(pose, a), second = readBody(pose, b);
    float3 n = normal_load(pair);
    float friction = sqrt(friction_load(a)) * sqrt(friction_load(b));
    float3 t = normalize(cross(n, abs(n.x) < 0.8 ? float3(1,0,0) : float3(0,1,0)));
    float3 s = cross(n,t);
    uint points = contact_count_load(pair);
    float change = 0.;
    for (uint k = 0; k < points; ++k) {
        uint slot = pair * 4 + k;
        float3 ra = anchor_a_load(slot) - first.centre;
        float3 rb = anchor_b_load(slot) - second.centre;
        float accumulated = normal_impulse_load(slot);
        float3 tangent = tangent_impulse_load(slot);
        if (warmStart) {
            float3 impulse = n * accumulated + tangent;
            applyImpulse(first, ra, -impulse);
            applyImpulse(second, rb, impulse);
            continue;
        }
        float3 relative = second.v - first.v + cross(second.w,rb) - cross(first.w,ra);
        float kn = dot(n, response(first,ra,n) + response(second,rb,n));
        float next = max(0., accumulated + (target_speed_load(slot) - dot(n,relative)) / kn);
        float3 normalChange = n * (next - accumulated);
        applyImpulse(first, ra, -normalChange);
        applyImpulse(second, rb, normalChange);
        normal_impulse_store(slot, next);
        change = max(change, abs(next - accumulated) * kn);
        // A stalled interval has no additional sliding distance. Its existing
        // friction impulse is already in the velocities. Re-project only the
        // normal rows to find a mutually nonclosing velocity for the patch.
        if (refine || speculative_load(pair) != 0) continue;
        relative = second.v - first.v + cross(second.w,rb) - cross(first.w,ra);
        float3 kt = response(first,ra,t) + response(second,rb,t);
        float3 ks = response(first,ra,s) + response(second,rb,s);
        float tt = dot(t,kt), ss = dot(s,ks), ts = dot(t,ks);
        float determinant = tt * ss - ts * ts;
        float vt = dot(t,relative), vs = dot(s,relative);
        float3 projected = tangent;
        if (determinant > 0) {
            projected += (t * (ts * vs - ss * vt) + s * (ts * vt - tt * vs)) / determinant;
        }
        float limit = friction * next;
        float magnitude = length(projected);
        if (magnitude > limit) {
            projected = determinant > 0 && limit > 0
                ? coneProject(t, s, tt, ts, ss, projected, limit) : projected * (limit / magnitude);
        }
        applyImpulse(first, ra, tangent - projected);
        applyImpulse(second, rb, projected - tangent);
        tangent_impulse_store(slot, projected);
        float d1 = dot(t, projected - tangent), d2 = dot(s, projected - tangent);
        change = max(change, length(float2(tt * d1 + ts * d2, ts * d1 + ss * d2)));
    }
    writeBody(a, first);
    writeBody(b, second);
    return change;
}

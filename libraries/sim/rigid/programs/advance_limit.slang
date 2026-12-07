// A separating plane at the current pose is a certificate for a finite
// interval: translation closes its gap at a constant projected speed and
// rotation moves either supporting point at most radius * angular speed.
// Each active component certifies travel on its own time interval.
struct Inputs { uint pair_capacity; uint pair_lanes; float contact_distance; };

// Exact support of the rotated endpoint along one fixed separating axis.
// The rotating point's projected second derivative is bounded by
// radius * |omega| * |omega cross axis|. Linear interpolation therefore
// overestimates its clearance by at most curvature * interval^2 / 8.
float supportGrowth(PairPose pose, uint body, float3 axis, float interval, out float curvature) {
    float3 w = angular_velocity_load(body);
    float speed = length(w);
    curvature = bound_radius_load(body) * speed * length(cross(w,axis));
    if (curvature == 0.) return 0.;
    float3 unit = w / speed;
    float sine, cosine;
    sincos(speed*interval, sine, cosine);
    float3 rotatedAxis = cosine*axis - sine*cross(unit,axis) + (1.-cosine)*dot(unit,axis)*unit;
    uint start = vertex_start_load(body), count = vertex_count_load(body);
    float before = -3.4028234e38, after = before;
    for (uint i = 0; i < count; ++i) {
        float3 arm = pairVertex(pose, start+i) - pairCentre(pose, body);
        before = max(before, dot(arm, axis));
        after = max(after, dot(arm, rotatedAxis));
    }
    return after-before;
}

bool certified(PairPose pose, uint a, uint b, float3 axis, float distance, float linear, float interval) {
    float ca, cb;
    float growth = supportGrowth(pose, a, axis, interval, ca) + supportGrowth(pose, b, -axis, interval, cb);
    // At fraction u of the interval, clearance is bounded below by
    // distance + net*u - bend*u*(1-u). Minimize that quadratic including
    // both endpoints. A separating trajectory may start inside the shell
    // provided its clearance never falls below the initial clearance.
    float net = linear*interval - growth;
    float bend = 0.5*(ca+cb)*interval*interval;
    if (bend==0.) return distance + min(0.,net)>=0.;
    float u = clamp((bend-net)/(2.*bend),0.,1.);
    return distance + u*(net-bend*(1.-u)) >= 0.;
}

// The reference face can turn away while its instantaneous world-space
// normal fails to separate the shapes. Its support is constant along a
// body-fixed axis. Certify all opposite vertices against that rotating plane.
bool rotatingFaceCertified(PairPose pose, uint face, uint other, float3 axis, float distance, float dt) {
    float3 wf = angular_velocity_load(face), wo = angular_velocity_load(other);
    float3 axisRate = cross(wf,axis);
    float turn = length(axisRate);
    uint count = vertex_count_load(other);
    if (turn == 0. || count == 0) return false;
    float3 delta = pairCentre(pose, other) - pairCentre(pose, face);
    float3 travel = velocity_load(other) - velocity_load(face);
    float radius = bound_radius_load(other), spin = length(wo);
    // For d = n dot x, |d''| <= |n''| |x| + 2 |n'| |x'| + |x''|.
    // Integrating twice bounds each vertex from below by a concave
    // quadratic, whose minimum on the swept interval is at an endpoint.
    float curvature = length(wf)*turn*(length(delta)+length(travel)*dt+radius)
                    + 2.*turn*(length(travel)+spin*radius) + spin*spin*radius;
    float current = 3.4028234e38, projected = current;
    uint start = vertex_start_load(other);
    for (uint i=0; i<count; ++i) {
        float3 arm = pairVertex(pose, start+i) - pairCentre(pose, other);
        float support = dot(axis,arm);
        float rate = dot(axis,travel+cross(wo,arm)) + dot(axisRate,delta+arm);
        current = min(current,support);
        projected = min(projected,support+rate*dt);
    }
    return distance + (projected-current) >= 0.5*curvature*dt*dt;
}

bool canAdvance(PairPose pose, uint a, uint b, uint kind, float3 axis, float distance, float linear, float dt) {
    if (certified(pose, a,b,axis,distance,linear,dt)) return true;
    if (kind > 2) return false;
    // Any body-fixed projection is valid for a polyhedral SAT pair. Try
    // the witness owner's frame first and then the opposite frame.
    bool faceB = kind == 1;
    uint first = faceB ? b : a, second = faceB ? a : b;
    float3 n = faceB ? -axis : axis;
    return rotatingFaceCertified(pose, first,second,n,distance,dt)
        || rotatingFaceCertified(pose, second,first,-n,distance,dt);
}

// A manifold prefers a nearby face to an edge so that the contact patch
// stays stable. Its plane can be inside the certified shell even when an
// edge plane still has clearance. After a zero-time refinement, try a bounded
// tile of geometric axes. Every candidate must certify the full swept
// supports independently of the manifold, including its angular motion.
float alternateInterval(PairPose pose, uint a, uint b, uint sweep, float shell, float remaining) {
    uint facesA = face_count_load(a), facesB = face_count_load(b);
    if (facesA == 0 || facesB == 0) return 0.;
    uint edgesA = edge_count_load(a), edgesB = edge_count_load(b);
    uint faces = facesA + facesB;
    const uint tile = 8;
    float best = 0.;
    float3 centres = pairCentre(pose, b) - pairCentre(pose, a);
    float3 relative = velocity_load(b) - velocity_load(a);
    for (uint k = 0; k < tile; ++k) {
        uint i = (sweep - 1) * tile + k;
        // Form the product only when it is known to fit below this index.
        if (i >= faces && (edgesB == 0 || (i - faces) / max(edgesB,1u) >= edgesA))
            i %= faces + edgesA * edgesB;
        float3 axis;
        if (i < facesA) axis = pairFaceNormal(pose, face_start_load(a) + i);
        else if (i < faces) axis = pairFaceNormal(pose, face_start_load(b) + i - facesA);
        else {
            uint edge = i - faces;
            uint ea = edge_start_load(a) + edge / edgesB, eb = edge_start_load(b) + edge % edgesB;
            float3 da = pairVertex(pose, edge_end_load(ea)) - pairVertex(pose, edge_begin_load(ea));
            float3 db = pairVertex(pose, edge_end_load(eb)) - pairVertex(pose, edge_begin_load(eb));
            axis = cross(da,db);
            float length2 = dot(axis,axis);
            if (length2 <= 0.) continue;
            axis *= rsqrt(length2);
        }
        if (dot(axis,centres) < 0.) axis = -axis;
        float high = -3.4028234e38, low = 3.4028234e38;
        uint startA = vertex_start_load(a), startB = vertex_start_load(b);
        for (uint v=0; v<vertex_count_load(a); ++v)
            high = max(high,dot(pairVertex(pose, startA+v)-pairCentre(pose, a),axis));
        for (uint v=0; v<vertex_count_load(b); ++v)
            low = min(low,dot(pairVertex(pose, startB+v)-pairCentre(pose, b),axis));
        float distance = dot(centres,axis) + low - high + shell;
        if (distance <= 0.) continue;
        float linear = dot(relative,axis);
        float closing = length(cross(angular_velocity_load(a),axis))*bound_radius_load(a)
                      + length(cross(angular_velocity_load(b),axis))*bound_radius_load(b) - linear;
        if (closing <= 0. || distance >= closing*remaining ||
            certified(pose, a,b,axis,distance,linear,remaining)) return remaining;
        best = max(best, distance / closing);
    }
    return min(best,remaining);
}

// The outgoing broad phase can reorder rows after the impulse solve.
// Only an actual solved manifold may use the resting-contact certificate.
bool solvedContact(uint pair, uint a, uint b) {
    uint old = cachedPair(pair, a, b);
    return old != missingPair && cached_contacts_load(old) != 0;
}

void processPair(float tickDuration, uint pair, Inputs inputs) {
    PairPose pose = samplePairPose(pair_a_load(pair), pair_b_load(pair), tickDuration);
    uint a = pair_a_load(pair), b = pair_b_load(pair);
    uint root = parent_load(inverse_mass_load(a)>0. ? a : b);
    float remaining = local_left_load(root);
    if (local_active_load(root)==0 ||
        (inverse_mass_load(a)>0. && inverse_mass_load(b)>0. && parent_load(b)!=root)) {
        safe_interval_store(pair,remaining); return;
    }
    float gap = separation_load(pair);
    float limit = remaining;
    float3 relative = velocity_load(b) - velocity_load(a);
    float3 axis = normal_load(pair);
    float linear = dot(relative, axis);
    float angularClosing = length(cross(angular_velocity_load(a),axis)) * bound_radius_load(a)
                  + length(cross(angular_velocity_load(b),axis)) * bound_radius_load(b);
    float closing = angularClosing - linear;
    if (closing > 0) {
        // Once the contact solver has acted, certify a small shell inside
        // the surface. Its thickness stays below either active solid's
        // inscribed radius. Already accumulated penetration consumes it.
        float ra = inradius_load(a), rb = inradius_load(b);
        float radius = ra > 0 && rb > 0 ? min(ra,rb) : max(ra,rb);
        // Outside the contact shell only free flight to the separating
        // plane is certified. A speculative solve may already have reduced
        // closing speed enough for this certificate to span the whole tick.
        float distance = gap > inputs.contact_distance ? gap : gap + 0.05 * radius;
        limit = min(limit, max(0.,distance) / closing);
        distance = max(0.,distance);
        if (limit < remaining) {
            uint kind = witness_kind_load(pair);
            if (canAdvance(pose, a,b,kind,axis,distance,linear,remaining)) {
                limit = remaining;
            } else {
                float high = remaining;
                for (uint i = 0; i < 5; ++i) {
                    float mid = 0.5 * (limit+high);
                    if (canAdvance(pose, a,b,kind,axis,distance,linear,mid)) limit = mid;
                    else high = mid;
                }
            }
        }
    }
    uint sweep = local_sweeps_load(root);
    if (sweep > 0 && limit < remaining && gap <= inputs.contact_distance) {
        float ra = inradius_load(a), rb = inradius_load(b);
        float radius = ra > 0. && rb > 0. ? min(ra,rb) : max(ra,rb);
        // After the first solve, an interior contact need not cast against
        // its own surface again. Certify that the centres cannot pass the
        // opposite support planes, including rotation throughout the step.
        float clearance = gap + radius - inputs.contact_distance;
        if (clearance > 0. && solvedContact(pair,a,b) &&
            canAdvance(pose, a,b,witness_kind_load(pair),axis,clearance,linear,remaining))
            limit = remaining;
        else if (limit == 0. && local_step_load(root) == 0.)
            limit = alternateInterval(pose, a,b,sweep,0.05*radius,remaining);
    }
    safe_interval_store(pair, limit);
}

void compute(ComputeContext ctx, Inputs inputs) {
    if (remaining_load(0) <= 0.) return;
    uint count = required_load(0);
    if (count > inputs.pair_capacity) return;
    for (uint pair = ctx.id.x; pair < count; pair += inputs.pair_lanes)
        processPair(ctx.dt, pair, inputs);
}

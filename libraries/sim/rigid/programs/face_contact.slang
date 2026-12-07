// One lane clips an incident face against the reference face side planes.
// Each input polygon edge contributes at most one additional vertex across
// the clipping of a convex polygon. Two scratch rows per lane allow a pass
// to read the previous polygon while writing the next.
struct Inputs { uint pair_capacity; uint pair_lanes; float contact_distance; };

uint corner(uint face, uint index) {
    return corner_vertex_load(corner_start_load(face) + index);
}

// An overflow is handled by the arena retry. Otherwise success means at
// least one pair of surface anchors survived both clipping and the shell.
bool clipFace(PairPose pose, uint pair, uint lane, uint stride, uint reference, uint incident,
             bool reversed, float3 n, float3 origin, float reach, float contactDistance) {
    uint size = corner_count_load(incident);
    uint sides = corner_count_load(reference);
    if (size + sides > stride) {
        clip_required_store(pair, size + sides);
        return true;
    }
    uint row = (2 * lane) * stride;
    uint next = row + stride;
    for (uint j = 0; j < size; ++j) {
        clip_point_store(row + j, pairVertex(pose, corner(incident, j)));
        // Encode incident and reference half-edges in disjoint ranges.
        uint previous = (j + size - 1) % size;
        clip_edge_store(row + j, 2 * (corner_start_load(incident) + previous));
    }
    for (uint side = 0; side < sides && size > 0; ++side) {
        float3 p = pairVertex(pose, corner(reference, side));
        float3 q = pairVertex(pose, corner(reference, (side + 1) % sides));
        float3 inward = cross(n, q - p);
        uint written = 0;
        float3 a = clip_point_load(row + size - 1);
        float da = dot(inward, a - p);
        for (uint j = 0; j < size; ++j) {
            float3 b = clip_point_load(row + j);
            float db = dot(inward, b - p);
            uint edge = clip_edge_load(row + j);
            uint boundary = 2 * (corner_start_load(reference) + side) + 1;
            if ((da < 0 && db > 0) || (da > 0 && db < 0)) {
                if (written == stride) { clip_required_store(pair, written + 1); return true; }
                clip_point_store(next + written, lerp(a, b, da / (da - db)));
                clip_edge_store(next + written++, da < 0 ? boundary : edge);
            }
            if (db >= 0) {
                if (written == stride) { clip_required_store(pair, written + 1); return true; }
                clip_point_store(next + written, b);
                clip_edge_store(next + written++, da < 0 && db == 0 ? boundary : edge);
            }
            a = b;
            da = db;
        }
        uint old = row; row = next; next = old;
        size = written;
    }

    // Keep the deepest point and spread the remaining anchors in the
    // tangent plane. Vertex order breaks equal-score ties.
    float3 chosen[4] = { origin, origin, origin, origin };
    uint live = 0;
    for (uint slot = 0; slot < 4; ++slot) {
        float best = -1;
        uint selected = 0;
        for (uint j = 0; j < size; ++j) {
            float3 p = clip_point_load(row + j);
            float depth = dot(n, origin - p);
            if (depth < -reach) continue;
            float score = depth + reach;
            if (slot > 0) {
                score = 3.4028234e38;
                for (uint k = 0; k < slot; ++k) {
                    float3 delta = cross(n, p - chosen[k]);
                    score = min(score, dot(delta, delta));
                }
                // A shared edge can clip to the same material point with a
                // few ulps of separation. It supplies one support constraint.
                float mergeDistance = 0.25 * contactDistance;
                if (score <= mergeDistance * mergeDistance) continue;
            }
            if (score > best) { best = score; selected = j; }
        }
        if (best < 0) break;
        float3 inc = clip_point_load(row + selected);
        float3 ref = inc + n * dot(n, origin - inc);
        uint outIndex = 4 * pair + slot;
        anchor_a_store(outIndex, reversed ? inc : ref);
        anchor_b_store(outIndex, reversed ? ref : inc);
        uint first = clip_edge_load(row + selected);
        uint second = clip_edge_load(row + (selected + 1) % size);
        feature_in_store(outIndex, first);
        feature_out_store(outIndex, second);
        chosen[slot] = inc;
        ++live;
    }
    contact_count_store(pair, live);
    return live != 0;
}

void processPair(float tickDuration, uint pair, uint lane, Inputs inputs) {
    PairPose pose = samplePairPose(pair_a_load(pair), pair_b_load(pair), tickDuration);
    uint kind = witness_kind_load(pair);
    // A revalidated separating axis has no features to clip. Pair rows may
    // still contain the previous sweep's constraint count.
    if (kind == separatedAxis) contact_count_store(pair, 0);
    if (kind > 1) return;
    uint stride = capacities_load(1);
    contact_count_store(pair, 0);
    clip_required_store(pair, 0);
    float gap = separation_load(pair);
    bool reversed = kind == 1;
    uint refBody = reversed ? pair_b_load(pair) : pair_a_load(pair);
    uint incBody = reversed ? pair_a_load(pair) : pair_b_load(pair);
    uint reference = face_start_load(refBody) + feature_a_load(pair);
    float3 n = pairFaceNormal(pose, reference);
    uint incident = face_start_load(incBody);
    // An irregular hull's most opposed normal may belong to a face
    // behind its supporting vertex. Clip a face that contains the support.
    float alignment = 2.;
    float lowest = 3.4028234e38;
    float3 origin = pairVertex(pose, corner(reference, 0));
    for (uint i = 0; i < face_count_load(incBody); ++i) {
        uint f = face_start_load(incBody) + i;
        float score = dot(n, pairFaceNormal(pose, f));
        float height = 3.4028234e38;
        for (uint j = 0; j < corner_count_load(f); ++j)
            height = min(height, dot(n, pairVertex(pose, corner(f, j)) - origin));
        if (height < lowest || (height == lowest && score < alignment)) {
            lowest = height;
            alignment = score;
            incident = f;
        }
    }
    float reach = inputs.contact_distance + max(0.,gap);
    if (clipFace(pose, pair,lane,stride,reference,incident,reversed,n,origin,reach,inputs.contact_distance) ||
        gap > inputs.contact_distance) return;

    // The extreme vertex can project outside this finite reference polygon.
    // Near the contact shell, search incident-side faces that actually overlap
    // its prism. Canonical face order breaks ties for a replacement patch.
    for (uint i = 0; i < face_count_load(incBody); ++i) {
        uint f = face_start_load(incBody) + i;
        if (f == incident || dot(n,pairFaceNormal(pose, f)) >= 0.) continue;
        bool withinShell = false;
        for (uint j = 0; j < corner_count_load(f); ++j)
            withinShell |= dot(n,pairVertex(pose, corner(f,j))-origin) <= reach;
        if (withinShell && clipFace(pose, pair,lane,stride,reference,f,reversed,n,origin,reach,inputs.contact_distance))
            return;
    }
}

void compute(ComputeContext ctx, Inputs inputs) {
    if (remaining_load(0) <= 0.) return;
    uint count = required_load(0);
    if (count > inputs.pair_capacity) return;
    for (uint pair = ctx.id.x; pair < count; pair += inputs.pair_lanes)
        processPair(ctx.dt, pair, ctx.id.x, inputs);
}

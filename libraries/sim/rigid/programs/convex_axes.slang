// Polyhedral SAT at the current poses. World vertices are indexed by shape
// ranges; normals are outward, and edge endpoints use the same vertex table.
// Positive separation is a lower bound on convex distance for advancement.
// A nonpositive result selects the face or edge pair for manifold generation.
// axis_lanes lanes of one workgroup test a pair's candidate axes together:
// A's faces, B's faces, then crossed edges in (i, j) order, each lane taking
// every axis_lanes-th candidate. Each kind keeps its largest gap, and equal
// gaps keep the earliest candidate, so the witness is the one a single lane
// walking every candidate in that order finds. pair_lanes counts pair slots.
struct Inputs { uint pair_capacity; uint pair_lanes; float contact_distance; uint same_pose; uint axis_lanes; };

// Per workgroup lane and candidate kind (A face, B face, crossed edges).
groupshared float bestGap[3 * 64];
groupshared uint bestIndex[3 * 64];
groupshared float3 bestAxis[3 * 64];
// Per pair slot: nonzero when the slot searches this round. Only the slot's
// leader writes its word, between the two barriers that open each round.
groupshared uint searching[64];

struct Witness {
    float gap;
    float3 axis; // canonical A toward B
    uint kind;   // 0: face A, 1: face B, 2: crossed edges
    uint first;
    uint second;
};

float projectSupport(PairPose pose, uint body, float3 axis, float3 origin) {
    uint start = vertex_start_load(body);
    uint count = vertex_count_load(body);
    float result = dot(pairVertex(pose, start) - origin, axis);
    for (uint i = 1; i < count; ++i)
        result = max(result, dot(pairVertex(pose, start + i) - origin, axis));
    return result;
}

float support(PairPose pose, uint body, float3 axis, float3 origin) {
    uint count = vertex_count_load(body);
    if (count <= 8) return projectSupport(pose, body, axis, origin);
    uint vertex = vertex_start_load(body);
    if (neighbor_start_load(vertex) == neighbor_start_load(vertex + 1))
        return projectSupport(pose, body, axis, origin);
    float4 rotation = pairRotation(pose, body);
    float3 localAxis = rotatePairFeature(float4(-rotation.xyz, rotation.w), axis);
    float value = dot(local_vertex_load(vertex), localAxis);
    // A strict ascent on the convex edge graph ends on the support plane.
    // Work in local coordinates so a large world offset cannot flatten the
    // differences between neighboring projections.
    for (uint step = 1; step < count; ++step) {
        uint next = vertex;
        uint end = neighbor_start_load(vertex + 1);
        for (uint i = neighbor_start_load(vertex); i < end; ++i) {
            uint candidate = neighbor_vertex_load(i);
            float projection = dot(local_vertex_load(candidate), localAxis);
            if (projection > value) {
                value = projection;
                next = candidate;
            }
        }
        if (next == vertex) break;
        vertex = next;
    }
    return dot(pairVertex(pose, vertex) - origin, axis);
}

struct EdgeNormals {
    float3 first;
    float3 second;
    float3 wedge;
};

EdgeNormals edgeNormals(PairPose pose, uint edge) {
    float3 first = pairFaceNormal(pose, edge_face_a_load(edge));
    float3 second = pairFaceNormal(pose, edge_face_b_load(edge));
    return {first, second, cross(first, second)};
}

bool sameHemisphere(float a, float b) {
    // Leave arcs near a boundary to the full edge test.
    return min(a, b) > 1e-6 || max(a, b) < -1e-6;
}

// An edge supports an axis when the axis lies in the positive span of
// its two adjacent outward normals. This selects the actual contact edges
// among parallel edges on a box and avoids projecting both hulls per axis.
bool supportsAxis(PairPose pose, uint body, uint edge, EdgeNormals normals, bool triangle, float3 axis) {
    if (triangle) {
        // Two antiparallel faces bound a triangle with zero thickness. The
        // edge is extreme iff its third vertex is behind its support plane.
        float3 origin = pairVertex(pose, edge_begin_load(edge));
        return support(pose, body,axis,origin) <= 1e-6 * length(pairVertex(pose, edge_end_load(edge))-origin);
    }
    return dot(cross(normals.first, axis), normals.wedge) >= 0 &&
           dot(cross(axis, normals.second), normals.wedge) >= 0;
}

float3 edgeDirection(PairPose pose, uint edge, float3 start) {
    return normalize(pairVertex(pose, edge_end_load(edge)) - start);
}

// For two axis-aligned rectangular solids every nonzero edge cross product
// is already a face axis. Use exact zeros so rotated and sheared hulls keep
// the full separating-axis test, including nearly aligned edge contacts.
bool axisAlignedBox(PairPose pose, uint body) {
    if (face_count_load(body) != 6 || edge_count_load(body) != 12 || vertex_count_load(body) != 8) return false;
    uint start = face_start_load(body), directions = 0;
    for (uint i = 0; i < 6; ++i) {
        float3 n = pairFaceNormal(pose, start + i);
        if (n.y == 0. && n.z == 0.) directions |= n.x > 0. ? 1u : 2u;
        else if (n.x == 0. && n.z == 0.) directions |= n.y > 0. ? 4u : 8u;
        else if (n.x == 0. && n.y == 0.) directions |= n.z > 0. ? 16u : 32u;
        else return false;
    }
    return directions == 63u;
}

bool settled(PairPose pose, uint pair, uint a, uint b, float dt, Inputs inputs) {
    // Impulses change velocities only. The outgoing broad phase rewrites
    // pair IDs but leaves every narrow-phase field at its original row.
    if (inputs.same_pose != 0 && pair < cached_count_load(0) &&
        cached_a_load(pair) == a && cached_b_load(pair) == b) return true;
    if (face_count_load(a) == 0 || face_count_load(b) == 0) {
        witness_kind_store(pair, 0xffffffff);
        return true;
    }
    bool unchanged = pose_unchanged_load(a) != 0 && pose_unchanged_load(b) != 0;
#ifndef RIGID_WORLD_FEATURES_ONLY
    // Shared world rows cannot certify an unchanged component-local pose.
    unchanged = unchanged && (inverse_mass_load(b) != 0. ||
        (!any(velocity_load(b) != 0.) && !any(angular_velocity_load(b) != 0.)));
#endif
    uint old = cachedPair(pair, a, b);
    if (old == missingPair) return false;
    uint kind = cached_kind_load(old);
    if (kind > 2 && kind != separatedAxis) return false;
    float3 axis = cached_normal_load(old);
    if (kind <= 2 && (inputs.same_pose != 0 || unchanged)) {
        uint3 saved = cached_axes_load(old);
        separation_store(pair, asfloat(saved.x));
        feature_a_store(pair, saved.y);
        feature_b_store(pair, saved.z);
        normal_store(pair, axis);
        witness_kind_store(pair, kind);
        return true;
    }
    if (kind <= 2 && asfloat(cached_axes_load(old).x) <= inputs.contact_distance) return false;
    float3 origin = pairVertex(pose, vertex_start_load(a));
    float gap = -projectSupport(pose, a, axis, origin) - projectSupport(pose, b, -axis, origin);
    float closing = length(cross(angular_velocity_load(a), axis)) * bound_radius_load(a)
                  + length(cross(angular_velocity_load(b), axis)) * bound_radius_load(b)
                  - dot(velocity_load(b) - velocity_load(a), axis);
    // Fresh projections must leave the pair outside the shell for the whole tick.
    if (gap <= inputs.contact_distance + max(0., closing) * dt) return false;
    separation_store(pair, gap);
    normal_store(pair, axis);
    witness_kind_store(pair, separatedAxis);
    return true;
}

struct Candidate {
    float gap;
    float3 axis;
    uint index; // order within its kind; none: 0xffffffff
};

void keep(inout Candidate best, float gap, float3 axis, uint index) {
    if (gap > best.gap) {
        best.gap = gap;
        best.axis = axis;
        best.index = index;
    }
}

// This lane's share of the candidates, visited in increasing order.
void search(PairPose pose, uint a, uint b, uint first, uint lanes, out Candidate found[3]) {
    for (uint k = 0; k < 3; ++k) {
        found[k].gap = -3.4028234e38;
        found[k].axis = float3(1, 0, 0);
        found[k].index = 0xffffffff;
    }
    uint facesA = face_count_load(a), facesB = face_count_load(b);
    bool triangleA = facesA == 2, triangleB = facesB == 2;
    uint edgesA = axisAlignedBox(pose, a) && axisAlignedBox(pose, b) ? 0 : edge_count_load(a);
    uint edgesB = edge_count_load(b);
    // The shape builder refuses hulls with more than 2^15 edges, so the
    // product, both face counts and the lane stride stay below 2^31.
    uint total = facesA + facesB + edgesA * edgesB;
    for (uint t = first; t < total; t += lanes) {
        if (t < facesA) {
            uint face = face_start_load(a) + t;
            float3 normal = pairFaceNormal(pose, face);
            float3 origin = pairVertex(pose, face_vertex_load(face));
            keep(found[0], -support(pose, b, -normal, origin), normal, t);
        } else if (t < facesA + facesB) {
            uint i = t - facesA, face = face_start_load(b) + i;
            float3 normal = pairFaceNormal(pose, face);
            float3 origin = pairVertex(pose, face_vertex_load(face));
            keep(found[1], -support(pose, a, -normal, origin), -normal, i);
        } else {
            uint e = t - facesA - facesB, i = e / edgesB, j = e % edgesB;
            uint ea = edge_start_load(a) + i;
            uint eb = edge_start_load(b) + j;
            EdgeNormals normalsA = edgeNormals(pose, ea), normalsB = edgeNormals(pose, eb);
            // A crossed edge can support the Minkowski difference only if
            // the two normal arcs reach each other's great circle. Reflecting
            // the B arc changes both signs, so the rejection is orientation free.
            if (!triangleA && !triangleB &&
                (sameHemisphere(dot(normalsA.first, normalsB.wedge), dot(normalsA.second, normalsB.wedge)) ||
                 sameHemisphere(dot(normalsB.first, normalsA.wedge), dot(normalsB.second, normalsA.wedge)))) continue;
            float3 pa = pairVertex(pose, edge_begin_load(ea));
            float3 da = edgeDirection(pose, ea, pa);
            float3 pb = pairVertex(pose, edge_begin_load(eb));
            float3 axis = cross(da, edgeDirection(pose, eb, pb));
            float squared = dot(axis, axis);
            if (squared <= 1e-14) continue;
            axis *= rsqrt(squared);
            if (supportsAxis(pose, a, ea, normalsA, triangleA, axis) && supportsAxis(pose, b, eb, normalsB, triangleB, -axis))
                keep(found[2], dot(pb - pa, axis), axis, e);
            else if (supportsAxis(pose, a, ea, normalsA, triangleA, -axis) && supportsAxis(pose, b, eb, normalsB, triangleB, axis))
                keep(found[2], dot(pa - pb, axis), -axis, e);
        }
    }
}

Witness witness(uint lane, uint kind, uint edgesB) {
    Witness w;
    w.gap = -3.4028234e38;
    w.axis = float3(1, 0, 0);
    w.kind = w.first = w.second = 0;
    uint slot = kind * 64 + lane, index = bestIndex[slot];
    if (index == 0xffffffff) return w;
    w.gap = bestGap[slot];
    w.axis = bestAxis[slot];
    w.kind = kind;
    w.first = kind == 2 ? index / edgesB : index;
    w.second = kind == 2 ? index % edgesB : 0;
    return w;
}

void finish(uint pair, uint a, uint b, uint lane, Inputs inputs) {
    uint edgesB = edge_count_load(b);
    Witness firstFace = witness(lane, 0, edgesB);
    Witness secondFace = witness(lane, 1, edgesB);
    Witness best = firstFace;
    if (secondFace.gap > best.gap) best = secondFace;
    Witness bestFace = best;
    Witness edge = witness(lane, 2, edgesB);
    if (edge.gap > best.gap) best = edge;
    // Near a support patch, tiny rotations can exchange nearly equal axes.
    // Keep a canonical reference face when its depth is within half the
    // contact shell. Separated pairs keep their strongest CCD certificate.
    if (best.gap <= inputs.contact_distance) {
        float tolerance = 0.5 * inputs.contact_distance;
        // Clip the incident solid against the fixed triangle. This retains
        // the support plane across a mesh seam and avoids clipping metre-
        // scale scenery edges repeatedly against a small resting body.
        if (face_count_load(b) == 2 && best.gap - secondFace.gap < tolerance) best = secondFace;
        else if (best.gap - firstFace.gap < tolerance) best = firstFace;
        else if (best.gap - bestFace.gap < tolerance) best = bestFace;
    }
    separation_store(pair, best.gap);
    normal_store(pair, best.axis);
    witness_kind_store(pair, best.kind);
    feature_a_store(pair, best.first);
    feature_b_store(pair, best.second);
}

void compute(ComputeContext ctx, Inputs inputs) {
    if (remaining_load(0) <= 0.) return;
    uint count = required_load(0);
    if (count > inputs.pair_capacity) return;
    uint lanes = inputs.axis_lanes;
    if (lanes == 0 || lanes > 64 || (lanes & (lanes - 1)) != 0) return;
    uint lane = ctx.id.x % 64, sub = lane % lanes, leader = lane - sub;
    // Every lane of a workgroup takes the same trip count, so each reaches
    // every barrier; a slot past the last pair searches nothing.
    for (uint base = ctx.id.x / 64 * (64 / lanes); base < count; base += inputs.pair_lanes) {
        uint pair = base + lane / lanes;
        bool active = pair < count;
        uint a = active ? pair_a_load(pair) : 0, b = active ? pair_b_load(pair) : 0;
        PairPose pose = {0xffffffff, float3(0.), float4(0.)};
        if (active) pose = samplePairPose(a, b, ctx.dt);
        // Every lane has finished reading the previous round's words.
        GroupMemoryBarrierWithGroupSync();
        if (sub == 0) searching[lane / lanes] = active && !settled(pose, pair, a, b, ctx.dt, inputs) ? 1 : 0;
        GroupMemoryBarrierWithGroupSync();
        active = searching[lane / lanes] != 0;
        Candidate found[3];
        if (active) search(pose, a, b, sub, lanes, found);
        for (uint k = 0; k < 3; ++k) {
            bestGap[k * 64 + lane] = active ? found[k].gap : -3.4028234e38;
            bestAxis[k * 64 + lane] = active ? found[k].axis : float3(1, 0, 0);
            bestIndex[k * 64 + lane] = active ? found[k].index : 0xffffffff;
        }
        GroupMemoryBarrierWithGroupSync();
        // Cached and empty rounds, common at rest, skip the reduction. A
        // one-lane slot has nothing to reduce and reads only its own words.
        bool searched = lanes == 1;
        for (uint slot = 0; lanes > 1 && slot < 64 / lanes; ++slot)
            searched = searched || searching[slot] != 0;
        if (!searched) continue;
        for (uint width = lanes / 2; width > 0; width /= 2) {
            if (sub < width) {
                for (uint k = 0; k < 3; ++k) {
                    uint to = k * 64 + lane, from = to + width;
                    float gap = bestGap[from];
                    uint index = bestIndex[from];
                    if (gap > bestGap[to] || (gap == bestGap[to] && index < bestIndex[to])) {
                        bestGap[to] = gap;
                        bestAxis[to] = bestAxis[from];
                        bestIndex[to] = index;
                    }
                }
            }
            GroupMemoryBarrierWithGroupSync();
        }
        if (active && sub == 0) finish(pair, a, b, leader, inputs);
    }
}

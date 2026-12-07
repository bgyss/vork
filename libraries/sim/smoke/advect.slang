#include "sim/smoke/grid.slang"
// d,t,f: cell-centred scalar generations. v: negative MAC face velocities.
// d1,t1,f1,v1: distinct outputs. No in-place neighbour updates.
#include "sim/smoke/velocity.slang"
// The first RK sample starts exactly on a cell centre or a MAC face.
float3 smoke_lattice_velocity(int3 p, int face) {
    float3 velocity;
    int3 back = int3(0);
    if (face >= 0) back[face] = 1;
    for (int axis = 0; axis < 3; ++axis) {
        float at = smoke_face(p,axis);
        if (axis == face) { velocity[axis] = at; continue; }
        int3 e = int3(0); e[axis] = 1;
        float sum = at + smoke_face(p+e,axis);
        if (face < 0) velocity[axis] = .5 * sum;
        else velocity[axis] = .25 * (sum + smoke_face(p-back,axis) + smoke_face(p+e-back,axis));
    }
    return velocity;
}
#ifdef SMOKE_SUBSTEPS
bool smoke_retry(float displacement) {
    if (displacement <= 1.) return false;
    substeps_atomic_max(0,uint(ceil(min(displacement,2147483648.))));
    return true;
}
#endif
float3 smoke_departure(int3 site, int face, float dt) {
    float3 q = float3(site);
    if (face >= 0) q[face] -= .5;
    float3 initial = smoke_lattice_velocity(site,face);
    if (all(initial == 0.)) return q;
    #ifdef SMOKE_SUBSTEPS
    float3 firstDistance = abs(dt*initial/SMOKE_CELL);
    if (smoke_retry(max(firstDistance.x,max(firstDistance.y,firstDistance.z)))) return q;
#endif
    float3 half=q-.5*dt*initial/SMOKE_CELL;
    float3 delta = -dt*smoke_velocity(half)/SMOKE_CELL;
#ifdef SMOKE_SUBSTEPS
    float distance = max(abs(delta.x),max(abs(delta.y),abs(delta.z)));
    if (smoke_retry(distance)) return q;
#endif
    float3 departure=q+delta;
#ifdef SMOKE_COLLIDERS
    int steps=int(ceil(min(1.,max(max(abs(delta.x),abs(delta.y)),abs(delta.z)))*2.));
    for(int i=1;i<=steps;++i) {
        float3 probe=q+(float(i)/float(steps))*delta;
        if((smoke_flags(int3(floor(probe+.5)))&8u)!=0u) return q+(float(i-1)/float(steps))*delta;
    }
#endif
    return departure;
}
// Each MAC component has its own lattice. A negative axis selects the
// cell-centred density, temperature and fuel triplet.
float3 smoke_donor(int3 p, int axis) {
    if (axis >= 0) return float3(smoke_face(p, axis));
#ifdef SMOKE_COMMITTED_VELOCITY
    if (in_halo(p)) return scalarHalo[halo_index(p)];
#endif
#ifdef SMOKE_OPEN
    if (any(p < 0) || any(p >= SMOKE_DIMS)) return float3(0.);
#endif
    uint j = smoke_index(p);
    if (j == 0xffffffffu) return float3(0.);
    return float3(d_load(j), t_load(j), fuel_load(j));
}

float3 smoke_minmod(float3 a, float3 b) {
    return .5 * (sign(a) + sign(b)) * min(abs(a), abs(b));
}
// Average two swept pieces of a unit cell. Each donor reconstructs a
// linear profile about its cell average with a minmod-limited slope.
// The correction is a slope difference, so it telescopes for uniform flow.
float3 smoke_remap_axis(float3 a, float3 b, float3 c, float3 d, float t) {
    float3 delta = c - b;
    float3 m0 = smoke_minmod(b - a, delta);
    float3 m1 = smoke_minmod(delta, d - c);
    return lerp(b, c, t) + .5 * t * (1. - t) * (m0 - m1);
}
float3 smoke_stencil_donor<let sharedStencil:bool>(int3 p, int axis) {
#ifdef SMOKE_COMMITTED_VELOCITY
    if (sharedStencil) {
        uint index = halo_index(p);
        return axis >= 0 ? float3(velocityHalo[index][max(axis,0)]) : scalarHalo[index];
    }
#endif
    return smoke_donor(p,axis);
}
// Apply the bounded one-dimensional remap successively in x, y and z.
// Face components use the same reconstruction on their own staggered grids.
float3 smoke_reconstruct<let sharedStencil:bool>(int3 lo,float3 f,int axis) {
    float3 planes[4];
    bool alignedY = f.y == 0.;
    bool alignedZ = f.z == 0.;
    for (int z = alignedZ ? 1 : 0; z < (alignedZ ? 2 : 4); z++) {
        float3 rows[4];
        for (int y = alignedY ? 1 : 0; y < (alignedY ? 2 : 4); y++) {
            int3 p = lo + int3(-1, y - 1, z - 1);
            if (f.x == 0.) {
                rows[y] = smoke_stencil_donor<sharedStencil>(p+int3(1,0,0),axis);
                continue;
            }
            rows[y] = smoke_remap_axis(smoke_stencil_donor<sharedStencil>(p, axis), smoke_stencil_donor<sharedStencil>(p + int3(1,0,0), axis),
                                    smoke_stencil_donor<sharedStencil>(p + int3(2,0,0), axis), smoke_stencil_donor<sharedStencil>(p + int3(3,0,0), axis), f.x);
        }
        planes[z] = alignedY ? rows[1] : smoke_remap_axis(rows[0], rows[1], rows[2], rows[3], f.y);
    }
    return alignedZ ? planes[1] : smoke_remap_axis(planes[0], planes[1], planes[2], planes[3], f.z);
}

float3 smoke_remap(float3 q, int axis) {
    if (axis >= 0) q[axis] += .5;
    int3 lo = int3(floor(q));
    float3 f = q - float3(lo);
    // At an exact lattice site the limiter correction and every other donor
    // have zero weight. This occurs throughout quiescent ambient air.
    if (all(f == 0.)) return smoke_donor(lo,axis);
#ifdef SMOKE_COMMITTED_VELOCITY
    if (in_halo(lo-1) && in_halo(lo+2)) return smoke_reconstruct<true>(lo,f,axis);
#endif
    return smoke_reconstruct<false>(lo,f,axis);
}

void smoke_advect(ComputeContext ctx) {
    uint id = ctx.id.x;
    int3 p = smoke_cell(id);
#ifdef SMOKE_SUBSTEPS
    uint donor = smoke_index(p);
    float prior = substeps_load(1)!=0u && donor!=0xffffffffu ? flame_load(donor) : 0.;
    flame_prior_store(id,prior);
    float displacement=0.;
    for (int axis=0;axis<3;++axis) {
        int3 e=int3(0);e[axis]=1;
        displacement=max(displacement,max(abs(smoke_face(p,axis)),abs(smoke_face(p+e,axis)))*ctx.dt/SMOKE_CELL[axis]);
    }
    if (smoke_retry(displacement)) return;
#endif
    float3 value = smoke_remap(smoke_departure(p,-1,ctx.dt), -1);
    d1_store(id, value.x);
    t1_store(id, value.y);
    fuel1_store(id, value.z);
    float3 velocity = 0.;
    for (int a = 0; a < 3; a++) {
#ifdef SMOKE_OPEN
        if (p[a] + 1 == SMOKE_DIMS[a]) {
            int3 upper = p;
            upper[a] += 1;
            high1_store(smoke_high_slot(p,a), smoke_remap(smoke_departure(upper,a,ctx.dt),a).x);
        }
#endif
        if (!smoke_wall(p, a))
            velocity[a] = smoke_remap(smoke_departure(p,a,ctx.dt), a).x;
    }
    v1_store(id, velocity);
}

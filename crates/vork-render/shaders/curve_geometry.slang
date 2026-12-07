import loop_bound;
#ifndef VORK_ATTRIBUTES
#define VORK_ATTRIBUTES 0
#endif
// Geometry reconstruction shared by native cubic and round-cone hits. Local
// parameter zero and one refer to the source keys on every backend.
import hit_geometry;
import stream;
import curve_intersection;
import vork_constants;

public bool curve_geometry_record<G:IHitGeometry>(G g,uint instance,out uint record) {
    record=g.word(instance * REG_RAY_SLOT_WORDS + 2u);
    return hit_geometry_kind<G>(g,record)==REG_HIT_KIND_CURVE;
}

public struct CurveSpan {
    public float4 a, b, c, d;
    public uint key, strand, left;
    public float inverse_count;
};
public CurveSpan curve_span<G:IHitGeometry>(G g, uint record, uint primitive) {
    let buffer = g.word(record+REG_HIT_CURVE_CONTROLS);
    let map = g.word(record+REG_HIT_CURVE_SPANS);
    let row = primitive * 5u;
    let first = g.load(map, row) * 4u;
    CurveSpan span;
    span.a = hit_vec4<G>(g, buffer, first);
    span.b = hit_vec4<G>(g, buffer, first + 4u);
    span.c = hit_vec4<G>(g, buffer, first + 8u);
    span.d = hit_vec4<G>(g, buffer, first + 12u);
    span.key = g.load(map, row + 1u);
    span.strand = g.load(map, row + 2u);
    span.left = g.load(map, row + 3u);
    span.inverse_count = asfloat(g.load(map, row + 4u));
    return span;
}

public float4 curve_center(CurveSpan span, float t, out float3 derivative) {
    let q = lerp(span.b, span.c, t);
    let u = lerp(lerp(span.a, span.b, t), q, t);
    let v = lerp(q, lerp(span.c, span.d, t), t);
    derivative = 3. * (v.xyz - u.xyz);
    return lerp(u, v, t);
}

float3 curve_side(float3 tangent) {
    let sign_z = tangent.z >= 0. ? 1. : -1.;
    let k = -1. / (sign_z + tangent.z);
    return float3(tangent.x * tangent.y * k, sign_z + tangent.y * tangent.y * k, -tangent.y);
}

public CurveCrossings curve_procedural_crossings<G:IHitGeometry>(G g, uint record, uint primitive,
        float3 origin, float3 direction, float minimum, float maximum, out uint span_id) {
    let buffer = g.word(record+REG_HIT_CURVE_CONES);
    let row = primitive * 12u;
    let start = hit_vec4<G>(g, buffer, row);
    let end = hit_vec4<G>(g, buffer, row + 4u);
    span_id = g.load(buffer, row + 8u);
    let caps = g.load(buffer, row + 9u);
    if ((caps & 4u)!=0u) { CurveSegmentHit miss={maximum,0.}; CurveCrossings empty={miss,miss}; return empty; }
    float3 root = float3(0.);
    float3 tip = float3(0.);
    if (caps != 0u) {
        let span = curve_span<G>(g, record, span_id);
        root = span.b.xyz - span.a.xyz;
        tip = span.c.xyz - span.d.xyz;
    }
    var hit = curve_cone_crossings(origin, direction, minimum, maximum, start, end, caps, root, tip);
    let lo=asfloat(g.load(buffer,row+10u));
    let hi=asfloat(g.load(buffer,row+11u));
    hit.first.parameter=lerp(lo,hi,hit.first.parameter);
    hit.last.parameter=lerp(lo,hi,hit.last.parameter);
    return hit;
}

public CurveSegmentHit nearest_curve_hit<G:IHitGeometry>(G g,uint record,uint primitive,float3 origin,float3 direction,
    float minimum,float maximum,out uint span) {
    return curve_procedural_crossings(g,record,primitive,origin,direction,minimum,maximum,span).first;
}

// Keep the far parameter and authored span while the hardware query stays
// on this cone. Point and curve consumers share the pending distance.
public CurveSegmentHit next_curve_hit<G:IHitGeometry>(G g,uint record,uint primitive,float3 origin,float3 direction,
    float minimum,float maximum,inout float pending,inout float far_parameter,inout uint span) {
    if(pending>=0.) {
        CurveSegmentHit hit={pending,far_parameter};
        pending=-1.;
        return hit;
    }
    let crossings=curve_procedural_crossings(g,record,primitive,origin,direction,minimum,maximum,span);
    pending=crossings.last.distance<maximum ? crossings.last.distance : -1.;
    far_parameter=crossings.last.parameter;
    return crossings.first;
}

// Reconstruct a local tangent plane at the exact hit. Longitudinal edges carry
// the two authored attribute rows, so texture footprints and material-bound
// attributes use the same interpolation as raster.
public HitTriangle curve_surface_plane<G:IHitGeometry>(G g, uint instance, uint object, uint span_id,
        float t, float3 local, float3 direction, float3x4 inverse, out float2 weights) {
    let record = g.word(instance * REG_RAY_SLOT_WORDS + 2u);
    let span = curve_span<G>(g, record, span_id);
    float3 derivative;
    let center = curve_center(span, t, derivative);
    let tangent = finite_unit_normal(derivative, finite_unit_normal(span.d.xyz - span.a.xyz, float3(0.,1.,0.)));
    // Orthonormal frame around the centreline for circumference UV.
    let side = curve_side(tangent);
    let binormal = cross(tangent, side);
    let offset = local - center.xyz;
#ifdef VORK_METAL_CURVES
    // Lift the signed distance across the ray-facing strip onto a semicircle.
    let incoming = -mul((float3x3)inverse, direction);
    let facing = finite_unit_normal(incoming - tangent * dot(tangent, incoming), side);
    let across = cross(tangent, facing);
    let width = clamp(dot(offset, across) / max(center.w, 1e-30), -1., 1.);
    let radial = facing * sqrt(max(0., 1. - width * width)) + across * width;
    let normal = radial;
#else
    let radial = finite_unit_normal(offset - tangent * dot(offset, tangent), side);
    let normal = finite_unit_normal(offset, radial);
#endif
    let angular = frac(atan2(dot(radial, binormal), dot(radial, side)) / 6.28318530718 + 1.);
    let root = t == 0. && span.left == 0u;
    let tip = t == 1. && (float(span.left + 1u) * span.inverse_count >= 0.99999994);
    let on_disk = (root || tip) && abs(dot(offset, tangent)) <= 2e-5 * center.w;
    HitTriangle plane = {};
    plane.object = object;
    plane.normal_matrix = (float3x3)inverse;
    plane.face = on_disk ? (root ? -tangent : tangent) : normal;
    plane.primitive_offset = span.strand - span_id;
    let attrs = g.word(record+REG_HIT_CURVE_ATTRIBUTES);
    let stride = g.word(record+REG_HIT_CURVE_STRIDE);
    let sweep = cross(tangent, radial) * (6.28318530718 * center.w);
    var rest_position = local;
    var rest_derivative = derivative;
    var rest_sweep = sweep;
    if (g.word(record+REG_HIT_CURVE_COMPUTED) != 0u) {
        let first = g.load(g.word(record+REG_HIT_CURVE_SPANS), span_id * 5u) * 4u;
        let buffer = g.word(record+REG_HIT_CURVE_REST);
        var rest = span;
        rest.a = hit_vec4<G>(g, buffer, first);
        rest.b = hit_vec4<G>(g, buffer, first + 4u);
        rest.c = hit_vec4<G>(g, buffer, first + 8u);
        rest.d = hit_vec4<G>(g, buffer, first + 12u);
        let origin = curve_center(rest, t, rest_derivative);
        let axis = finite_unit_normal(rest_derivative, tangent);
        let x = curve_side(axis);
        let y = cross(axis, x);
        let radius_scale = center.w > 0. ? origin.w / center.w : 0.;
        rest_position = origin.xyz + radius_scale * (dot(offset, side) * x + dot(offset, binormal) * y);
        let rest_radial = dot(radial, side) * x + dot(radial, binormal) * y;
        rest_sweep = cross(axis, rest_radial) * (6.28318530718 * origin.w);
    }
    let edge = on_disk ? radial * center.w : derivative;
    // A flat end has one longitudinal coordinate over the complete disk.
    let end_key = span.key + uint(tip);
    for (uint i = 0; i < 3; ++i) {
        let right = i == 1u;
        let u = right ? 1. : 0.;
        let row = (on_disk ? end_key : span.key + uint(right)) * stride;
        HitCorner c = {};
        c.POSITION = local + (u - t) * edge + (i == 2u ? sweep : float3(0.));
        c.rest = rest_position + (u - t) * (on_disk ? edge : rest_derivative) + (i == 2u ? rest_sweep : float3(0.));
        c.NORMAL = plane.face;
        c.TANGENT = float4(tangent, 2.);
        c.TEXCOORD_0 = float2(angular + (i == 2u ? 1. : 0.), (float(span.left) + (on_disk ? t : u)) * span.inverse_count);
        c.TEXCOORD_1 = float2(float(span.strand), 0.);
        c.COLOR_0 = hit_vec4<G>(g, attrs, row);
#if defined(VORK_ATTRIBUTES) && VORK_ATTRIBUTES > 0
        [unroll] for(uint a = 0u; a < VORK_ATTRIBUTES; ++a) {
            c.attributes[a] = stride == 0u ? float4(0.) : hit_vec4<G>(g, attrs, row + 4u + a * 4u);
        }
#endif
        plane.c[i] = c;
    }
#ifdef VORK_HIT_ATTRIBUTE_TABLE
    plane.attribute_buffer = attrs;
    plane.attribute_count = stride == 0u ? 0u : stride / 4u - 1u;
    plane.attribute_corner = (on_disk ? uint3(end_key) : uint3(span.key, span.key + 1u, span.key)) * stride + 4u;
#endif
#ifdef VORK_MESH_SURFACE_CALLS
    // Material units reconstruct triangle, splat and curve hits independently.
    plane.instance = callable_instance(instance,REG_HIT_KIND_CURVE);
#endif
    weights = float2(t, 0.);
    return plane;
}

import vork_prelude;
#ifdef VORK_METAL_CURVES
import curve_query;
#endif
#ifdef VORK_NATIVE_CURVES
#ifdef VORK_METAL_CURVES
// A flat curve extends across the ray, so its interior and centreline have
// the same ray depth. Intersect the tangent plane for a disk-cap candidate.
public float ribbon_distance<G:IHitGeometry>(G g, uint record, inout MetalCurveQuery q,
        float parameter, RayDesc ray) {
    let span = curve_span<G>(g, record, q.CandidatePrimitiveIndex());
    float3 derivative;
    let point = curve_center(span, parameter, derivative);
    let direction = q.CandidateObjectRayDirection();
    let delta = point.xyz - q.CandidateObjectRayOrigin();
    if (parameter == 0. || parameter == 1.) {
        let denominator = dot(derivative, direction);
        if (denominator != 0.) {
            let depth = dot(derivative, delta) / denominator;
            let radial = depth * direction - delta;
            if (depth >= ray.TMin && depth <= ray.TMax && dot(radial, radial) <= point.w * point.w)
                return depth;
        }
    }
    let depth = dot(delta, direction) / dot(direction, direction);
    return clamp(depth, ray.TMin, ray.TMax);
}
#endif
public float3 curve_strand_origin<G:IHitGeometry>(RaytracingAccelerationStructure scene,G g,uint object,uint strand,float3 world,float3 error,float3 outward,float3 direction) {
#ifdef VORK_METAL_CURVES
    // A ray-facing ribbon has one surface crossing and no interior to exit.
    return surface_ray_origin(world,error,direction,direction);
#else
    let epsilon=max(max(error.x,error.y),error.z);
    if(dot(outward,direction)>=0.) return surface_ray_origin(world,error,outward,direction);
    RayDesc ray;
    ray.Origin=world; ray.Direction=direction; ray.TMin=max(epsilon,1e-9); ray.TMax=REG_FP32_MAX;
    RayQuery<RAY_FLAG_NONE> q;
    q.TraceRayInline(scene,RAY_FLAG_FORCE_NON_OPAQUE,255u,ray);
    for(uint trips=0u;q.Proceed();trips++) {
        if(loop_exhausted(trips,REG_RAY_QUERY_CANDIDATE_ALLOWANCE,REG_LOOP_SITE_CURVE_ORIGIN)) return world+epsilon*direction;
        if(q.CandidateInstanceID()!=object || q.CandidateType()!=CANDIDATE_PROCEDURAL_PRIMITIVE) continue;
        uint record;
        if(!curve_geometry_record<G>(g,q.CandidateInstanceIndex(),record)) continue;
        var span=q.CandidatePrimitiveIndex();
        let maximum=q.CommittedStatus()!=COMMITTED_NOTHING ? q.CommittedRayT() : ray.TMax;
        let shape=nearest_curve_hit<G>(g,record,q.CandidatePrimitiveIndex(),q.CandidateObjectRayOrigin(),
            q.CandidateObjectRayDirection(),ray.TMin,maximum,span);
        if(shape.distance<maximum && g.load(g.word(record+REG_HIT_CURVE_SPANS),span*5u+2u)==strand)
            q.CommitProceduralPrimitiveHit(shape.distance);
    }
    let distance=q.CommittedStatus()!=COMMITTED_NOTHING ? q.CommittedRayT() : 0.;
    return world+(distance+epsilon)*direction;
#endif
}
#endif
